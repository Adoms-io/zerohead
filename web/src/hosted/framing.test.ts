import { describe, expect, it } from "vitest";
import {
  FramingError,
  MAX_PIECE_BYTES,
  MAX_REQUEST_BYTES,
  MessageAssembler,
  splitMessage,
} from "./framing";

function join(messages: Uint8Array[]): string | null {
  const assembler = new MessageAssembler();
  let text: string | null = null;
  for (const message of messages) text = assembler.push(message);
  return text;
}

describe("framing", () => {
  it("carries a small message in one piece flagged as the last", () => {
    const messages = splitMessage('{"id":"1","method":"connect.status"}');
    expect(messages).toHaveLength(1);
    expect(messages[0]![0]).toBe(0x00);
    expect(join(messages)).toBe('{"id":"1","method":"connect.status"}');
  });

  it("carries an empty message", () => {
    const messages = splitMessage("");
    expect(messages).toHaveLength(1);
    expect(Array.from(messages[0]!)).toEqual([0x00]);
    expect(join(messages)).toBe("");
  });

  it("splits a message larger than one frame, never past the largest channel message", () => {
    // 2,000,000 bytes of two-byte characters: 1,048,551 is odd, so a piece ends inside one.
    const text = JSON.stringify({ id: "9", method: "memory.write", params: { body: "é".repeat(999_900) } });
    const messages = splitMessage(text);
    expect(messages.length).toBe(2);
    for (const message of messages) expect(message.length).toBeLessThanOrEqual(1_048_552);
    expect(messages[0]![0]).toBe(0x01);
    expect(messages[0]!.length).toBe(MAX_PIECE_BYTES + 1);
    expect(messages.at(-1)![0]).toBe(0x00);
    // A piece boundary may fall inside a character: the pieces are joined before the text is read.
    expect(join(messages)).toBe(text);
  });

  it("a message of exactly one piece is one message", () => {
    const text = "a".repeat(MAX_PIECE_BYTES);
    expect(splitMessage(text)).toHaveLength(1);
    expect(splitMessage(text + "a")).toHaveLength(2);
  });

  it("refuses a request the computer would close the session for", () => {
    expect(() => splitMessage("a".repeat(MAX_REQUEST_BYTES + 1))).toThrow(RangeError);
    expect(() => splitMessage("a".repeat(MAX_REQUEST_BYTES))).not.toThrow();
  });

  it("joins what the computer sends in pieces, and keeps messages apart", () => {
    const assembler = new MessageAssembler();
    const a = splitMessage("x".repeat(MAX_PIECE_BYTES * 2 + 5));
    expect(a).toHaveLength(3);
    for (const piece of a.slice(0, -1)) expect(assembler.push(piece)).toBeNull();
    expect(assembler.push(a.at(-1)!)?.length).toBe(MAX_PIECE_BYTES * 2 + 5);
    expect(assembler.push(splitMessage("next")[0]!)).toBe("next");
  });

  it("refuses an empty channel message, an unknown flag and text that is not UTF-8", () => {
    expect(() => new MessageAssembler().push(new Uint8Array())).toThrow(FramingError);
    expect(() => new MessageAssembler().push(new Uint8Array([0x02, 0x41]))).toThrow(FramingError);
    expect(() => new MessageAssembler().push(new Uint8Array([0x00, 0xff, 0xfe]))).toThrow(FramingError);
  });
});
