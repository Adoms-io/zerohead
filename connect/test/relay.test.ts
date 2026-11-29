import { evictDurableObject, runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { utf8Encode } from "../src/crypto/encoding.js";
import {
  decodeClosePayload,
  decodeRelayFrame,
  encodeClosePayload,
  encodeRelayFrame,
  findFreeConnId,
  RELAY_CLOSE,
  RELAY_MAX_CONN_ID,
  RELAY_MAX_PAYLOAD_BYTES,
  RelayFrameType,
} from "../src/relay/framing.js";
import {
  apiFetch,
  connectTestWebSocket,
  generateP256PublicKey,
  signUpUser,
} from "./helpers.js";

async function setupAccountWithComputerAndDevices(deviceCount = 1) {
  const owner = await signUpUser(`relay-${crypto.randomUUID()}@example.com`);

  if (deviceCount > 1) {
    await env.DB.prepare(
      `INSERT OR IGNORE INTO plans (id, max_computers, max_devices, created_at) VALUES ('team', 2, 10, ?)`,
    )
      .bind(Date.now())
      .run();
    await env.DB.prepare(
      `INSERT INTO account_plans (user_id, plan_id, updated_at) VALUES (?, 'team', ?)
       ON CONFLICT(user_id) DO UPDATE SET plan_id = 'team'`,
    )
      .bind(owner.user.id, Date.now())
      .run();
  }

  const compKey = await generateP256PublicKey();
  const compRes = await apiFetch("/v1/computers", {
    method: "POST",
    headers: { "Content-Type": "application/json", Cookie: owner.cookie },
    body: JSON.stringify({ name: "Relay Mac", public_key: compKey.base64url }),
  });
  const { computer, credential } = (await compRes.json()) as {
    computer: { id: string };
    credential: string;
  };

  const devices: Array<{ id: string }> = [];
  for (let i = 0; i < deviceCount; i++) {
    const dk = await generateP256PublicKey();
    const dRes = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: `Device ${i + 1}`, public_key: dk.base64url }),
    });
    const { device } = (await dRes.json()) as { device: { id: string } };
    devices.push(device);
  }

  return { owner, computer, credential, devices };
}

describe("WebSocket Relay (Durable Objects Hibernation)", () => {
  it("pipes opaque binary messages both ways between a computer and two devices", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(2);
    const [dev1, dev2] = devices as [{ id: string }, { id: string }];

    // Connect fake computer
    const compConn = await connectTestWebSocket("/v1/relay/computer", {
      Authorization: `Bearer ${credential}`,
    });
    expect(compConn.status).toBe(101);
    const comp = compConn.socket!;

    // Status reflects online computer
    const statusRes = await apiFetch(`/v1/computers/${computer.id}/status`, {
      headers: { Cookie: owner.cookie },
    });
    expect(statusRes.status).toBe(200);
    expect(await statusRes.json()).toEqual({
      computer_id: computer.id,
      online: true,
      device_connections: 0,
    });

    // Connect fake device 1
    const d1Conn = await connectTestWebSocket(
      `/v1/relay/device/${computer.id}?device_id=${dev1.id}`,
      { Cookie: owner.cookie },
    );
    expect(d1Conn.status).toBe(101);
    const d1 = d1Conn.socket!;

    const open1Raw = await comp.nextMessage();
    expect(open1Raw).toBeInstanceOf(Uint8Array);
    const open1 = decodeRelayFrame(open1Raw as Uint8Array);
    expect(open1.type).toBe(RelayFrameType.OPEN);
    expect(new TextDecoder().decode(open1.payload)).toBe(dev1.id);

    // Connect fake device 2
    const d2Conn = await connectTestWebSocket(
      `/v1/relay/device/${computer.id}?device_id=${dev2.id}`,
      { Authorization: `Bearer ${owner.bearerToken}` },
    );
    expect(d2Conn.status).toBe(101);
    const d2 = d2Conn.socket!;

    const open2 = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(open2.type).toBe(RelayFrameType.OPEN);
    expect(new TextDecoder().decode(open2.payload)).toBe(dev2.id);
    expect(open2.connId).not.toBe(open1.connId);

    // Device 1 -> Computer
    const payload1ToC = new Uint8Array([0xde, 0xad, 0xbe, 0xef, 0x01]);
    d1.ws.send(payload1ToC);
    const fromD1 = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(fromD1.type).toBe(RelayFrameType.DATA);
    expect(fromD1.connId).toBe(open1.connId);
    expect(Array.from(fromD1.payload)).toEqual(Array.from(payload1ToC));

    // Device 2 -> Computer
    const payload2ToC = new Uint8Array([0xca, 0xfe, 0xba, 0xbe, 0x02]);
    d2.ws.send(payload2ToC);
    const fromD2 = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(fromD2.type).toBe(RelayFrameType.DATA);
    expect(fromD2.connId).toBe(open2.connId);
    expect(Array.from(fromD2.payload)).toEqual(Array.from(payload2ToC));

    // Computer -> Device 1 and Computer -> Device 2 (verify zero crosstalk)
    const replyToD1 = new Uint8Array([0x11, 0x22, 0x33]);
    const replyToD2 = new Uint8Array([0x44, 0x55, 0x66, 0x77]);
    comp.ws.send(encodeRelayFrame(RelayFrameType.DATA, open1.connId, replyToD1));
    comp.ws.send(encodeRelayFrame(RelayFrameType.DATA, open2.connId, replyToD2));

    const recvD1 = (await d1.nextMessage()) as Uint8Array;
    const recvD2 = (await d2.nextMessage()) as Uint8Array;
    expect(Array.from(recvD1)).toEqual(Array.from(replyToD1));
    expect(Array.from(recvD2)).toEqual(Array.from(replyToD2));

    // Auto-response ping/pong without waking DO
    d1.ws.send("ping");
    expect(await d1.nextMessage()).toBe("pong");
    comp.ws.send("ping");
    expect(await comp.nextMessage()).toBe("pong");

    // Computer sends CLOSE for device 2 -> device 2 closes with exact code, device 1 stays open
    comp.ws.send(
      encodeRelayFrame(
        RelayFrameType.CLOSE,
        open2.connId,
        encodeClosePayload(RELAY_CLOSE.UNAUTHORIZED.code, RELAY_CLOSE.UNAUTHORIZED.reason),
      ),
    );
    const d2Close = await d2.waitForClose();
    expect(d2Close.code).toBe(RELAY_CLOSE.UNAUTHORIZED.code);
    expect(d2Close.reason).toBe(RELAY_CLOSE.UNAUTHORIZED.reason);

    // Device 1 still works, then closes cleanly -> computer receives CLOSE frame
    d1.ws.send(utf8Encode("still-alive"));
    const stillAlive = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(stillAlive.connId).toBe(open1.connId);
    expect(new TextDecoder().decode(stillAlive.payload)).toBe("still-alive");

    d1.close(1000, "bye");
    const closeFrame = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(closeFrame.type).toBe(RelayFrameType.CLOSE);
    expect(closeFrame.connId).toBe(open1.connId);
    expect(decodeClosePayload(closeFrame.payload).code).toBe(1000);

    comp.close();
  });

  it("closes immediately with 4002 when a device connects while the computer is offline", async () => {
    const { owner, computer, devices } = await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    const dConn = await connectTestWebSocket(
      `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
      { Cookie: owner.cookie },
    );
    expect(dConn.status).toBe(101);
    const closeEvent = await dConn.socket!.waitForClose();
    expect(closeEvent.code).toBe(RELAY_CLOSE.COMPUTER_OFFLINE.code);
    expect(closeEvent.reason).toBe(RELAY_CLOSE.COMPUTER_OFFLINE.reason);
  });

  it("ignores computer frames for a connection that is gone, and closes 1002 only on a malformed frame", async () => {
    const { owner, computer, credential, devices } = await setupAccountWithComputerAndDevices(1);
    const connectComputer = async () =>
      (await connectTestWebSocket("/v1/relay/computer", { Authorization: `Bearer ${credential}` }))
        .socket!;
    const connectDevice = async () =>
      (
        await connectTestWebSocket(`/v1/relay/device/${computer.id}?device_id=${devices[0]!.id}`, {
          Cookie: owner.cookie,
        })
      ).socket!;

    const comp = await connectComputer();
    const device = await connectDevice();
    const open = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(open.type).toBe(RelayFrameType.OPEN);

    // PROTOCOL.md §6.3: DATA or CLOSE for a conn_id with no live device socket is dropped.
    const stale = open.connId + 1000;
    comp.ws.send(encodeRelayFrame(RelayFrameType.DATA, stale, utf8Encode("nobody")));
    comp.ws.send(encodeRelayFrame(RelayFrameType.CLOSE, stale, encodeClosePayload(4400, "x")));
    // The computer socket and the live device are untouched: the next frame still arrives.
    comp.ws.send(encodeRelayFrame(RelayFrameType.DATA, open.connId, utf8Encode("still here")));
    expect(await device.nextMessage()).toEqual(utf8Encode("still here"));
    device.ws.send(utf8Encode("and back"));
    const back = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(back.connId).toBe(open.connId);
    expect(back.payload).toEqual(utf8Encode("and back"));

    // Each malformed frame closes the computer socket with 1002 and its devices with 4002.
    const malformed: Uint8Array[] = [
      new Uint8Array([RelayFrameType.DATA, 0, 0]), // shorter than the header
      new Uint8Array([RelayFrameType.DATA, 0, 0, 0, 0, 1]), // conn_id 0
      new Uint8Array([0x09, 0, 0, 0, 1]), // unknown type
      encodeRelayFrame(RelayFrameType.OPEN, open.connId, utf8Encode("device")), // OPEN from a computer
    ];
    let currentComputer = comp;
    let currentDevice = device;
    for (const frame of malformed) {
      currentComputer.ws.send(frame);
      expect((await currentComputer.waitForClose()).code).toBe(RELAY_CLOSE.PROTOCOL_ERROR.code);
      expect((await currentDevice.waitForClose()).code).toBe(RELAY_CLOSE.COMPUTER_OFFLINE.code);
      currentComputer = await connectComputer();
      currentDevice = await connectDevice();
      await currentComputer.nextMessage();
    }
    currentComputer.close();
  });

  it("replaces an existing computer socket on reconnect and handles clean computer disconnect", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    // 1. First computer connects, device connects
    const comp1 = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;
    const dev1 = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    await comp1.nextMessage(); // OPEN

    // 2. Second computer connects while first is still open -> replaces first
    const comp2 = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;

    const comp1Close = await comp1.waitForClose();
    expect(comp1Close.code).toBe(RELAY_CLOSE.REPLACED.code);
    expect(comp1Close.reason).toBe(RELAY_CLOSE.REPLACED.reason);

    const dev1Close = await dev1.waitForClose();
    expect(dev1Close.code).toBe(RELAY_CLOSE.COMPUTER_RECONNECTED.code);

    // 3. Device reconnects to new computer socket -> traffic flows
    const dev2 = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const openOnComp2 = decodeRelayFrame((await comp2.nextMessage()) as Uint8Array);
    expect(openOnComp2.type).toBe(RelayFrameType.OPEN);

    dev2.ws.send(new Uint8Array([1, 2, 3, 4]));
    const dataOnComp2 = decodeRelayFrame((await comp2.nextMessage()) as Uint8Array);
    expect(Array.from(dataOnComp2.payload)).toEqual([1, 2, 3, 4]);

    // 4. Computer disconnects -> device immediately receives 4002 computer_offline
    comp2.close(1000, "shutting_down");
    const dev2Close = await dev2.waitForClose();
    expect(dev2Close.code).toBe(RELAY_CLOSE.COMPUTER_OFFLINE.code);
    expect(dev2Close.reason).toBe(RELAY_CLOSE.COMPUTER_OFFLINE.reason);
  });

  it("closes all computer and device sockets with 4003 when the computer is unlinked", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    const comp = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;
    const devWs = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    await comp.nextMessage(); // OPEN

    const unlinkRes = await apiFetch(`/v1/computers/${computer.id}`, {
      method: "DELETE",
      headers: { Cookie: owner.cookie },
    });
    expect(unlinkRes.status).toBe(200);

    const [compClose, devClose] = await Promise.all([
      comp.waitForClose(),
      devWs.waitForClose(),
    ]);
    expect(compClose.code).toBe(RELAY_CLOSE.COMPUTER_UNLINKED.code);
    expect(compClose.reason).toBe(RELAY_CLOSE.COMPUTER_UNLINKED.reason);
    expect(devClose.code).toBe(RELAY_CLOSE.COMPUTER_UNLINKED.code);
    expect(devClose.reason).toBe(RELAY_CLOSE.COMPUTER_UNLINKED.reason);
  });

  it("lets a computer unlink itself with its own credential, closing every socket with 4003", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;
    const comp = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;
    const devWs = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    await comp.nextMessage(); // OPEN

    // An account session is not the computer's credential, and no credential is nothing.
    const asOwner = await apiFetch("/v1/computers/me", {
      method: "DELETE",
      headers: { Cookie: owner.cookie },
    });
    expect(asOwner.status).toBe(401);
    expect((await apiFetch("/v1/computers/me", { method: "DELETE" })).status).toBe(401);

    const unlinked = await apiFetch("/v1/computers/me", {
      method: "DELETE",
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(unlinked.status).toBe(200);
    expect(await unlinked.json()).toEqual({ unlinked: true, computer_id: computer.id });

    const [compClose, devClose] = await Promise.all([comp.waitForClose(), devWs.waitForClose()]);
    expect(compClose.code).toBe(RELAY_CLOSE.COMPUTER_UNLINKED.code);
    expect(devClose.code).toBe(RELAY_CLOSE.COMPUTER_UNLINKED.code);

    // The credential is dead, the slot is free, and a second unlink is refused.
    const again = await apiFetch("/v1/computers/me", {
      method: "DELETE",
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(again.status).toBe(401);
    const me = (await (
      await apiFetch("/v1/me", { headers: { Cookie: owner.cookie } })
    ).json()) as { usage: { computers: number } };
    expect(me.usage.computers).toBe(0);
  });

  it("tells a computer the names of its account's devices, and nothing to anyone else", async () => {
    const { owner, credential, devices } = await setupAccountWithComputerAndDevices(1);
    const listed = await apiFetch("/v1/computers/me/devices", {
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(listed.status).toBe(200);
    const body = (await listed.json()) as {
      devices: Array<{ id: string; name: string; public_key_hash: string }>;
    };
    expect(body.devices.map((device) => device.id)).toEqual(devices.map((device) => device.id));
    expect(body.devices[0]!.name.length).toBeGreaterThan(0);
    expect(Object.keys(body.devices[0]!).sort()).toEqual(["id", "name", "public_key_hash"]);

    const asOwner = await apiFetch("/v1/computers/me/devices", { headers: { Cookie: owner.cookie } });
    expect(asOwner.status).toBe(401);
    const forged = await apiFetch("/v1/computers/me/devices", {
      headers: { Authorization: "Bearer zhc_not-a-credential" },
    });
    expect(forged.status).toBe(401);
  });

  it("closes device sockets with 4004 when a device is removed", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    const comp = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;
    const devWs = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const open = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);

    const delRes = await apiFetch(`/v1/devices/${dev.id}`, {
      method: "DELETE",
      headers: { Cookie: owner.cookie },
    });
    expect(delRes.status).toBe(200);

    const devClose = await devWs.waitForClose();
    expect(devClose.code).toBe(RELAY_CLOSE.DEVICE_REMOVED.code);
    const closeOnComp = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(closeOnComp.type).toBe(RelayFrameType.CLOSE);
    expect(closeOnComp.connId).toBe(open.connId);

    comp.close();
  });

  it("enforces the 1 MiB message size limit, connection cap, and rate limit", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    const comp = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;

    // 1. Exact 1 MiB payload succeeds
    const devWs = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const open = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);

    const maxValid = new Uint8Array(RELAY_MAX_PAYLOAD_BYTES);
    maxValid[0] = 0xaa;
    maxValid[maxValid.length - 1] = 0x55;
    devWs.ws.send(maxValid);

    const forwarded = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(forwarded.connId).toBe(open.connId);
    expect(forwarded.payload.byteLength).toBe(RELAY_MAX_PAYLOAD_BYTES);
    expect(forwarded.payload[0]).toBe(0xaa);
    expect(forwarded.payload[forwarded.payload.length - 1]).toBe(0x55);

    // 2. 1 MiB + 1 byte closes device socket with 1009 message_too_big
    const oversized = new Uint8Array(RELAY_MAX_PAYLOAD_BYTES + 1);
    devWs.ws.send(oversized);

    const oversizeClose = await devWs.waitForClose();
    expect(oversizeClose.code).toBe(RELAY_CLOSE.MESSAGE_TOO_BIG.code);
    expect(oversizeClose.reason).toBe(RELAY_CLOSE.MESSAGE_TOO_BIG.reason);
    const closeNotif = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(closeNotif.type).toBe(RelayFrameType.CLOSE);
    expect(closeNotif.connId).toBe(open.connId);

    // 3. Connection cap (configured to 4 in vitest.config.ts)
    const capSockets = [];
    for (let i = 0; i < 4; i++) {
      const s = (
        await connectTestWebSocket(
          `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
          { Cookie: owner.cookie },
        )
      ).socket!;
      await comp.nextMessage(); // OPEN
      capSockets.push(s);
    }

    const fifth = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const capClose = await fifth.waitForClose();
    expect(capClose.code).toBe(RELAY_CLOSE.TOO_MANY_CONNECTIONS.code);

    for (const s of capSockets) {
      s.close();
      await comp.nextMessage(); // CLOSE
    }

    // 4. Rate limiting (configured to 25 msgs / 10s in vitest.config.ts)
    const rateDev = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    await comp.nextMessage(); // OPEN

    for (let i = 0; i < 26; i++) {
      rateDev.ws.send(new Uint8Array([i]));
    }
    const rateClose = await rateDev.waitForClose();
    expect(rateClose.code).toBe(RELAY_CLOSE.RATE_LIMITED.code);

    comp.close();
  });

  it("preserves routing state across Durable Object hibernation eviction", async () => {
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    const comp = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;
    const devWs = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const open = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);

    // Force DO eviction with hibernatable WebSockets kept alive
    const stub = env.COMPUTER_RELAY.getByName(computer.id);
    await evictDurableObject(stub, { webSockets: "hibernate" });

    // Messages must still route both ways after waking from hibernation
    const msg = utf8Encode("after-hibernation");
    devWs.ws.send(msg);
    const onComp = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(onComp.type).toBe(RelayFrameType.DATA);
    expect(onComp.connId).toBe(open.connId);
    expect(new TextDecoder().decode(onComp.payload)).toBe("after-hibernation");

    comp.ws.send(
      encodeRelayFrame(RelayFrameType.DATA, open.connId, utf8Encode("reply-after-hibernation")),
    );
    const onDev = (await devWs.nextMessage()) as Uint8Array;
    expect(new TextDecoder().decode(onDev)).toBe("reply-after-hibernation");

    devWs.close();
    comp.close();
  });

  it("rejects unauthorized relay connections across accounts or with invalid credentials", async () => {
    const { owner, computer, devices } = await setupAccountWithComputerAndDevices(1);
    const otherUser = await signUpUser(`intruder-${crypto.randomUUID()}@example.com`);
    const otherDevKey = await generateP256PublicKey();
    const otherDevRes = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: otherUser.cookie },
      body: JSON.stringify({ name: "Intruder Phone", public_key: otherDevKey.base64url }),
    });
    const { device: otherDev } = (await otherDevRes.json()) as { device: { id: string } };

    // Bad computer credential -> 401
    const badComp = await connectTestWebSocket("/v1/relay/computer", {
      Authorization: "Bearer zhc_invalid_credential_value_12345",
    });
    expect(badComp.status).toBe(401);

    // Other user cannot connect to owner's computer -> 404
    const crossAcct = await connectTestWebSocket(
      `/v1/relay/device/${computer.id}?device_id=${otherDev.id}`,
      { Cookie: otherUser.cookie },
    );
    expect(crossAcct.status).toBe(404);

    // Owner cannot connect with unregistered device_id -> 403
    const unregDev = await connectTestWebSocket(
      `/v1/relay/device/${computer.id}?device_id=00000000-0000-0000-0000-000000000000`,
      { Cookie: owner.cookie },
    );
    expect(unregDev.status).toBe(403);

    // Non-WebSocket request -> 426
    const noUpgrade = await apiFetch(
      `/v1/relay/device/${computer.id}?device_id=${devices[0]!.id}`,
      { headers: { Cookie: owner.cookie } },
    );
    expect(noUpgrade.status).toBe(426);
  });

  it("never reuses a live conn_id on wraparound and closes with 4010 when conn_ids are exhausted", async () => {
    // 1. Pure allocator wraparound & exhaustion unit checks
    expect(findFreeConnId(RELAY_MAX_CONN_ID, new Set([1]))).toEqual({
      connId: RELAY_MAX_CONN_ID,
      next: 1,
    });
    expect(findFreeConnId(1, new Set([1, RELAY_MAX_CONN_ID]))).toEqual({
      connId: 2,
      next: 3,
    });
    expect(findFreeConnId(1, new Set([1, 2]), 2)).toBeNull();
    expect(findFreeConnId(1, new Set([1, 2]), 3)).toEqual({ connId: 3, next: 1 });

    // 2. Live Durable Object wraparound: conn_id=1 stays open while counter wraps 0xffffffff -> 1
    const { owner, computer, credential, devices } =
      await setupAccountWithComputerAndDevices(1);
    const dev = devices[0]!;

    const comp = (
      await connectTestWebSocket("/v1/relay/computer", {
        Authorization: `Bearer ${credential}`,
      })
    ).socket!;

    // First device gets conn_id = 1 and stays connected
    const devA = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const openA = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(openA.type).toBe(RelayFrameType.OPEN);
    expect(openA.connId).toBe(1);

    // Advance next_conn_id to 0xffffffff in DO SQLite
    const stub = env.COMPUTER_RELAY.getByName(computer.id);
    await runInDurableObject(stub, async (_instance, state) => {
      state.storage.sql.exec(
        `UPDATE relay_meta SET value = ? WHERE key = 'next_conn_id'`,
        RELAY_MAX_CONN_ID,
      );
    });

    // Second device gets 0xffffffff (wrapping next_conn_id to 1)
    const devB = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const openB = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(openB.type).toBe(RelayFrameType.OPEN);
    expect(openB.connId).toBe(RELAY_MAX_CONN_ID);

    // Third device MUST skip live conn_id=1 and receive conn_id=2
    const devC = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const openC = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(openC.type).toBe(RelayFrameType.OPEN);
    expect(openC.connId).toBe(2);

    // Verify zero crosstalk between devA (conn_id=1) and devC (conn_id=2)
    comp.ws.send(encodeRelayFrame(RelayFrameType.DATA, openA.connId, utf8Encode("for-A")));
    comp.ws.send(encodeRelayFrame(RelayFrameType.DATA, openC.connId, utf8Encode("for-C")));
    expect(new TextDecoder().decode((await devA.nextMessage()) as Uint8Array)).toBe("for-A");
    expect(new TextDecoder().decode((await devC.nextMessage()) as Uint8Array)).toBe("for-C");

    // 3. Exhaustion in live DO: cap allocatable conn_ids to 2 while conn_ids 1 and 2 are both live
    devB.close();
    await comp.nextMessage(); // CLOSE for devB

    await runInDurableObject(stub, async (instance) => {
      const currentEnv = (instance as unknown as { env: Record<string, unknown> }).env;
      Object.defineProperty(instance, "env", {
        value: { ...currentEnv, RELAY_MAX_CONN_ID: "2" },
        configurable: true,
      });
    });

    // Next device connection MUST be closed immediately with 4010 conn_id_exhausted
    const devExhausted = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const exhaustedClose = await devExhausted.waitForClose();
    expect(exhaustedClose.code).toBe(RELAY_CLOSE.CONN_ID_EXHAUSTED.code);
    expect(exhaustedClose.reason).toBe(RELAY_CLOSE.CONN_ID_EXHAUSTED.reason);

    // Existing live sockets remain healthy; closing devA frees conn_id=1 for reuse
    devA.close();
    const closeA = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(closeA.type).toBe(RelayFrameType.CLOSE);
    expect(closeA.connId).toBe(1);

    const devReused = (
      await connectTestWebSocket(
        `/v1/relay/device/${computer.id}?device_id=${dev.id}`,
        { Cookie: owner.cookie },
      )
    ).socket!;
    const openReused = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(openReused.type).toBe(RelayFrameType.OPEN);
    expect(openReused.connId).toBe(1);

    devReused.close();
    devC.close();
    comp.close();
  });
});
