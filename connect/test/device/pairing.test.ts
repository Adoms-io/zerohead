import { describe, expect, it } from "vitest";
import { base64UrlDecode } from "../../device/bytes.js";
import { DeviceClient, DeviceRequestError, MemoryKeyStore } from "../../device/index.js";

function clientWith(answer: (url: string, init: RequestInit) => Response) {
  const calls: Array<{ url: string; init: RequestInit }> = [];
  const client = new DeviceClient({
    baseUrl: "https://connect.example/",
    keyStore: new MemoryKeyStore(),
    sessionToken: `zhd_${"x".repeat(43)}`,
    fetch: (async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      return answer(url, init);
    }) as typeof fetch,
  });
  return { client, calls };
}

describe("pairing with a code", () => {
  it("sends the code, a name and this device's public key, and hands back what the service says", async () => {
    const { client, calls } = clientWith(
      () =>
        Response.json(
          { device: { id: "d1", name: "Phone" }, computer: { id: "c1" }, credential: "zhd_secret" },
          { status: 201 },
        ),
    );
    const paired = await client.pair("ABCDE-FGHJK", "Phone");
    expect(paired.credential).toBe("zhd_secret");
    expect(calls).toHaveLength(1);
    expect(calls[0]!.url).toBe("https://connect.example/v1/pairing/redeem");
    expect(calls[0]!.init.method).toBe("POST");
    const sent = JSON.parse(calls[0]!.init.body as string) as Record<string, string>;
    expect(sent["code"]).toBe("ABCDE-FGHJK");
    expect(sent["name"]).toBe("Phone");
    expect(base64UrlDecode(sent["public_key"]!)).toHaveLength(65);
    // The key sent is the key the client keeps, so the pass later binds to it.
    expect(sent["public_key"]).toBe(Buffer.from(await client.publicKey()).toString("base64url"));
  });

  it("reports a refused code with the service's error code, and a paired session as null when there is none", async () => {
    const { client } = clientWith((url) =>
      url.endsWith("/redeem")
        ? Response.json(
            { error: { code: "invalid_pairing_code", message: "That code is not valid." } },
            { status: 400 },
          )
        : Response.json({ paired: null }),
    );
    await expect(client.pair("ABCDE-FGHJK", "Phone")).rejects.toMatchObject({
      status: 400,
      code: "invalid_pairing_code",
    });
    await expect(client.pair("ABCDE-FGHJK", "Phone")).rejects.toBeInstanceOf(DeviceRequestError);
    expect(await client.pairedSession()).toBeNull();
  });
});
