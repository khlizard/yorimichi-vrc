import { describe, expect, it } from "vitest";
import { isBrowserShortcut } from "./browserGuards";

const key = (k: string, m: { ctrl?: boolean; shift?: boolean; alt?: boolean; code?: string } = {}) => ({
  key: k,
  code: m.code,
  ctrlKey: !!m.ctrl,
  shiftKey: !!m.shift,
  altKey: !!m.alt,
});
const prod = { dev: false, editable: false };
const dev = { dev: true, editable: false };

describe("isBrowserShortcut", () => {
  it("blocks reload in production only", () => {
    expect(isBrowserShortcut(key("F5"), prod)).toBe(true);
    expect(isBrowserShortcut(key("F5"), dev)).toBe(false);
    expect(isBrowserShortcut(key("r", { ctrl: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("r", { ctrl: true }), dev)).toBe(false);
    expect(isBrowserShortcut(key("R", { ctrl: true, shift: true }), dev)).toBe(true);
  });

  it("blocks print, find, zoom and devtools", () => {
    expect(isBrowserShortcut(key("p", { ctrl: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("f", { ctrl: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("F3"), prod)).toBe(true);
    expect(isBrowserShortcut(key("=", { ctrl: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("-", { ctrl: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("0", { ctrl: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("Add", { ctrl: true, code: "NumpadAdd" }), prod)).toBe(true);
    expect(isBrowserShortcut(key("I", { ctrl: true, shift: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("F12"), prod)).toBe(true);
  });

  it("blocks history navigation keys", () => {
    expect(isBrowserShortcut(key("ArrowLeft", { alt: true }), prod)).toBe(true);
    expect(isBrowserShortcut(key("BrowserBack"), prod)).toBe(true);
  });

  it("does not block keys the app or the OS uses", () => {
    expect(isBrowserShortcut(key("c", { ctrl: true }), prod)).toBe(false);
    expect(isBrowserShortcut(key("a", { ctrl: true }), prod)).toBe(false);
    expect(isBrowserShortcut(key("F4", { alt: true }), prod)).toBe(false);
    expect(isBrowserShortcut(key("a"), prod)).toBe(false);
    expect(isBrowserShortcut(key("Enter", { ctrl: true }), prod)).toBe(false);
    expect(isBrowserShortcut(key("[", {}), prod)).toBe(false);
    expect(isBrowserShortcut(key("ArrowLeft"), prod)).toBe(false);
    expect(isBrowserShortcut(key("v", { ctrl: true }), { dev: false, editable: true })).toBe(false);
  });
});
