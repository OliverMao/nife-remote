import { useState } from "react";
import { useT } from "../lib/i18n";
import type { RemoteSession } from "../lib/session";
import { IconChevron } from "./Icons";

type Modifier = "ctrl" | "alt" | "shift" | "win";

interface KeyDef {
  code: string;
  label: string;
  /** Shift 状态下显示的字，比如 1 上面的 ! */
  shift?: string;
  /** flex 宽度权重 */
  weight?: number;
  /** 这个键和 modifier 一样是切换状态 */
  modifier?: Modifier | "caps" | "fn";
}

const modifierCodes: Record<Modifier, string> = {
  ctrl: "ControlLeft",
  alt: "AltLeft",
  shift: "ShiftLeft",
  win: "MetaLeft",
};

const row1: KeyDef[] = [
  { code: "Backquote", label: "`", shift: "~" },
  { code: "Digit1", label: "1", shift: "!" },
  { code: "Digit2", label: "2", shift: "@" },
  { code: "Digit3", label: "3", shift: "#" },
  { code: "Digit4", label: "4", shift: "$" },
  { code: "Digit5", label: "5", shift: "%" },
  { code: "Digit6", label: "6", shift: "^" },
  { code: "Digit7", label: "7", shift: "&" },
  { code: "Digit8", label: "8", shift: "*" },
  { code: "Digit9", label: "9", shift: "(" },
  { code: "Digit0", label: "0", shift: ")" },
  { code: "Minus", label: "-", shift: "_" },
  { code: "Equal", label: "=", shift: "+" },
  { code: "Backspace", label: "⌫", weight: 1.55 },
];

const row2: KeyDef[] = [
  { code: "Tab", label: "Tab", weight: 1.25 },
  { code: "KeyQ", label: "Q" },
  { code: "KeyW", label: "W" },
  { code: "KeyE", label: "E" },
  { code: "KeyR", label: "R" },
  { code: "KeyT", label: "T" },
  { code: "KeyY", label: "Y" },
  { code: "KeyU", label: "U" },
  { code: "KeyI", label: "I" },
  { code: "KeyO", label: "O" },
  { code: "KeyP", label: "P" },
  { code: "BracketLeft", label: "[", shift: "{" },
  { code: "BracketRight", label: "]", shift: "}" },
  { code: "Backslash", label: "\\", shift: "|", weight: 1.05 },
];

const row3: KeyDef[] = [
  { code: "CapsLock", label: "Caps", weight: 1.5, modifier: "caps" },
  { code: "KeyA", label: "A" },
  { code: "KeyS", label: "S" },
  { code: "KeyD", label: "D" },
  { code: "KeyF", label: "F" },
  { code: "KeyG", label: "G" },
  { code: "KeyH", label: "H" },
  { code: "KeyJ", label: "J" },
  { code: "KeyK", label: "K" },
  { code: "KeyL", label: "L" },
  { code: "Semicolon", label: ";", shift: ":" },
  { code: "Quote", label: "'", shift: '"' },
  { code: "Enter", label: "Enter", weight: 1.8 },
];

const row4: KeyDef[] = [
  { code: "ShiftLeft", label: "Shift", weight: 1.8, modifier: "shift" },
  { code: "KeyZ", label: "Z" },
  { code: "KeyX", label: "X" },
  { code: "KeyC", label: "C" },
  { code: "KeyV", label: "V" },
  { code: "KeyB", label: "B" },
  { code: "KeyN", label: "N" },
  { code: "KeyM", label: "M" },
  { code: "Comma", label: ",", shift: "<" },
  { code: "Period", label: ".", shift: ">" },
  { code: "Slash", label: "/", shift: "?" },
  { code: "ShiftRight", label: "Shift", weight: 1.8, modifier: "shift" },
];

const row5: KeyDef[] = [
  { code: "ControlLeft", label: "Ctrl", weight: 1.05, modifier: "ctrl" },
  { code: "MetaLeft", label: "Win", weight: 1.05, modifier: "win" },
  { code: "AltLeft", label: "Alt", weight: 1.05, modifier: "alt" },
  { code: "Space", label: "Space", weight: 5.4 },
  { code: "Fn", label: "Fn", weight: 0.95, modifier: "fn" },
  { code: "MetaRight", label: "Win", weight: 0.95, modifier: "win" },
  { code: "ArrowLeft", label: "←", weight: 0.9 },
  { code: "ArrowDown", label: "↓", weight: 0.9 },
  { code: "ArrowUp", label: "↑", weight: 0.9 },
  { code: "ArrowRight", label: "→", weight: 0.9 },
];

const fnRow: KeyDef[] = [
  { code: "Escape", label: "Esc", weight: 1.1 },
  { code: "F1", label: "F1" },
  { code: "F2", label: "F2" },
  { code: "F3", label: "F3" },
  { code: "F4", label: "F4" },
  { code: "F5", label: "F5" },
  { code: "F6", label: "F6" },
  { code: "F7", label: "F7" },
  { code: "F8", label: "F8" },
  { code: "F9", label: "F9" },
  { code: "F10", label: "F10" },
  { code: "F11", label: "F11" },
  { code: "F12", label: "F12" },
  { code: "Insert", label: "Ins", weight: 1.1 },
  { code: "Home", label: "Home", weight: 1.15 },
  { code: "PageUp", label: "PgUp", weight: 1.15 },
  { code: "Delete", label: "Del", weight: 1.1 },
  { code: "End", label: "End", weight: 1.15 },
  { code: "PageDown", label: "PgDn", weight: 1.15 },
];

const rows = [row1, row2, row3, row4, row5];

/**
 * 手机远控自己的虚拟键盘：
 * - 标准 PC 键位，不需要系统软键盘
 * - Ctrl/Alt/Shift/Win 是下一次按键生效的修饰键
 * - Fn 展开 F1–F12 / Insert / Home / PgUp / Delete / End / PgDn
 * - 整个键盘在远控舞台里，横屏/伪横屏时跟着旋转，不会触发系统键盘
 * - 顶部保留一个文本输入框，需要中文/输入法时仍可单独使用系统键盘
 */
export function MobileKeyboard({
  s,
  rotation,
  onClose,
}: {
  s: RemoteSession;
  rotation: number;
  onClose: () => void;
}) {
  const t = useT();
  const [mods, setMods] = useState<Set<Modifier>>(new Set());
  const [caps, setCaps] = useState(false);
  const [fn, setFn] = useState(false);

  const toggleMod = (modifier: Modifier | "caps" | "fn") => {
    if (modifier === "caps") {
      setCaps((v) => !v);
      s.sendCombo(["CapsLock"]);
      return;
    }
    if (modifier === "fn") {
      setFn((v) => !v);
      return;
    }
    setMods((current) => {
      const next = new Set(current);
      if (next.has(modifier)) next.delete(modifier);
      else next.add(modifier);
      return next;
    });
  };

  const press = (key: KeyDef) => {
    if (key.modifier) {
      toggleMod(key.modifier);
      return;
    }
    const codes: string[] = [];
    if (mods.has("ctrl")) codes.push(modifierCodes.ctrl);
    if (mods.has("alt")) codes.push(modifierCodes.alt);
    if (mods.has("shift")) codes.push(modifierCodes.shift);
    if (mods.has("win")) codes.push(modifierCodes.win);
    codes.push(key.code);
    s.sendCombo(codes);
    // 修饰键只作用于下一次按键，避免用户忘记松开导致后面的输入全是组合键。
    if (mods.size > 0) setMods(new Set());
  };

  return (
    <div className="mob-kb-layer">
      <div className={`mob-kb ${rotation !== 0 ? "landscape" : ""}`}>
        <div className="mob-kb-head">
          <span>{t("mobile.keyboard")}</span>
          <button onClick={onClose} aria-label={t("mobile.close")} title={t("mobile.close")}>
            <IconChevron size={18} />
          </button>
        </div>

        {fn && (
          <div className="mob-kb-fnrow">
            {fnRow.map((key) => (
              <button
                key={key.code}
                className="mob-kb-key"
                onClick={() => press(key)}
              >
                {key.label}
              </button>
            ))}
          </div>
        )}

        <div className="mob-kb-keys">
          {rows.map((row, index) => (
            <div className="mob-kb-row" key={index}>
              {row.map((key) => {
                const active =
                  (key.modifier === "caps" && caps) ||
                  (key.modifier === "fn" && fn) ||
                  (key.modifier !== undefined &&
                    key.modifier !== "caps" &&
                    key.modifier !== "fn" &&
                    mods.has(key.modifier));
                return (
                  <button
                    key={`${key.code}-${key.label}-${index}`}
                    className={`mob-kb-key ${active ? "on" : ""}`}
                    style={{ flex: key.weight ?? 1 }}
                    onClick={() => press(key)}
                    aria-pressed={key.modifier ? active : undefined}
                  >
                    <span className="mob-kb-label">
                      {mods.has("shift") && key.shift ? key.shift : key.label}
                    </span>
                    {key.shift && !mods.has("shift") && (
                      <span className="mob-kb-sub">{key.shift}</span>
                    )}
                  </button>
                );
              })}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
