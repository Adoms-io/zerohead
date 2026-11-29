export interface SocketHandlers {
  onOpen: () => void;
  onBinary: (data: Uint8Array) => void;
  onText: (text: string) => void;
  onClose: (code: number, reason: string) => void;
  onError: () => void;
}

export interface RelaySocket {
  send(data: Uint8Array): void;
  sendText(text: string): void;
  close(code: number, reason: string): void;
}

export interface SocketOpener {
  open(url: string, headers: Record<string, string>, handlers: SocketHandlers): RelaySocket;
}

/**
 * Browser WebSocket. Custom headers are ignored: the browser sends cookies for
 * a same-origin relay. Tests and Node pass a different opener.
 *
 * `onOpen` runs from the socket's open event, after any bytes queued by
 * `send` before the handshake finished.
 */
export const browserSocketOpener: SocketOpener = {
  open(url, _headers, handlers) {
    const ws = new WebSocket(url);
    ws.binaryType = "arraybuffer";
    const queued: Array<{ binary: Uint8Array } | { text: string }> = [];
    let opened = false;
    const flush = (item: { binary: Uint8Array } | { text: string }) => {
      if ("text" in item) ws.send(item.text);
      else ws.send(item.binary);
    };
    ws.addEventListener("open", () => {
      opened = true;
      for (const item of queued) flush(item);
      queued.length = 0;
      handlers.onOpen();
    });
    ws.addEventListener("message", (event) => {
      if (typeof event.data === "string") {
        handlers.onText(event.data);
        return;
      }
      if (event.data instanceof ArrayBuffer) {
        handlers.onBinary(new Uint8Array(event.data));
        return;
      }
      handlers.onClose(1003, "unsupported_data");
    });
    ws.addEventListener("close", (event) => {
      handlers.onClose(event.code === 0 ? 1006 : event.code, event.reason || "");
    });
    ws.addEventListener("error", () => handlers.onError());
    return {
      send(data) {
        if (!opened) queued.push({ binary: data });
        else ws.send(data);
      },
      sendText(text) {
        if (!opened) queued.push({ text });
        else ws.send(text);
      },
      close(code, reason) {
        ws.close(code, reason);
      },
    };
  },
};
