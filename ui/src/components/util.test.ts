import { describe, expect, it } from "vitest";
import { isImeKey } from "./util";

const native = (isComposing: boolean, keyCode: number) => ({ isComposing, keyCode }) as KeyboardEvent;

describe("isImeKey", () => {
  it("is false for a plain key", () => {
    expect(isImeKey(native(false, 13))).toBe(false);
  });

  it("is true while composing, and for keyCode 229 even when isComposing is already false", () => {
    expect(isImeKey(native(true, 13))).toBe(true);
    expect(isImeKey(native(false, 229))).toBe(true);
  });

  it("reads the native event of a React event", () => {
    const react = { nativeEvent: native(true, 13), keyCode: 13 } as unknown as Parameters<typeof isImeKey>[0];
    expect(isImeKey(react)).toBe(true);
  });
});
