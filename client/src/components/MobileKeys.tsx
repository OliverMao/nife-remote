// 手机端的按键条（只在网页控制台的 ?mobile=1 里显示）。
//
// 触摸屏没有实体键盘：这里给一个能调起系统输入法的文本框（发文字），再给一排常用按键
// （Esc / Tab / 回车 / 退格 / 方向键 / 复制粘贴等）。按键走 RemoteSession 的同一套输入协议。
import { useState } from "react";
import { useT } from "../lib/i18n";
import type { RemoteSession } from "../lib/session";
import { IconKeyboard } from "./Icons";

/** [按钮文字, 要按下的键（见 InputEvent 的 code）] */
const KEYS: [string, string[]][] = [
  ["Esc", ["Escape"]],
  ["Tab", ["Tab"]],
  ["↵", ["Enter"]],
  ["⌫", ["Backspace"]],
  ["←", ["ArrowLeft"]],
  ["↑", ["ArrowUp"]],
  ["↓", ["ArrowDown"]],
  ["→", ["ArrowRight"]],
  ["Ctrl+C", ["ControlLeft", "KeyC"]],
  ["Ctrl+V", ["ControlLeft", "KeyV"]],
  ["Ctrl+Z", ["ControlLeft", "KeyZ"]],
  ["Alt+Tab", ["AltLeft", "Tab"]],
  ["Win", ["MetaLeft"]],
  ["Ctrl+Alt+Del", ["ControlLeft", "AltLeft", "Delete"]],
];

export function MobileKeys({ s }: { s: RemoteSession }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");

  const sendText = () => {
    if (!text) return;
    s.sendText(text);
    setText("");
  };

  return (
    <div className={`mobile-keys ${open ? "open" : ""}`}>
      {open && (
        <div className="mobile-keys-panel">
          <div className="mobile-keys-text">
            <input
              value={text}
              onChange={(e) => setText(e.target.value)}
              placeholder={t("mobile.text")}
              aria-label={t("mobile.text")}
              enterKeyHint="send"
              onKeyDown={(e) => {
                if (e.key !== "Enter") return;
                e.preventDefault();
                if (text) sendText();
                else s.sendCombo(["Enter"]);
              }}
            />
            <button className="mobile-keys-send" onClick={sendText} disabled={!text}>
              {t("mobile.send")}
            </button>
          </div>
          <div className="mobile-keys-grid">
            {KEYS.map(([label, codes]) => (
              <button key={label} onClick={() => s.sendCombo(codes)}>
                {label}
              </button>
            ))}
          </div>
        </div>
      )}
      <button
        className={`mobile-keys-toggle ${open ? "on" : ""}`}
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
      >
        <IconKeyboard size={18} />
        <span>{open ? t("mobile.close") : t("mobile.keyboard")}</span>
      </button>
    </div>
  );
}
