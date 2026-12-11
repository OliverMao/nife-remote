// 账号菜单（标题栏右上角那个人像）：已登录之后才有——改密码 / 退出登录。
//
// 登录 / 注册是整页的（见 LoginView）：没登录时整个窗口只有登录页，进不来主界面。
import { useState, type FormEvent } from "react";
import { api, toProblem, type AccountInfo, type Problem } from "../lib/api";
import { useT } from "../lib/i18n";
import { problemText } from "../lib/messages";
import { store, useStore } from "../lib/store";
import { IconUser } from "./Icons";
import { Popover } from "./Popover";

export function AccountButton() {
  const t = useT();
  const account = useStore((s) => s.account);
  const [open, setOpen] = useState(false);
  const label = account ? account.nickname?.trim() || (account.wechat ? t("account.wechatName") : account.name) : t("account.title");
  return (
    <div className="menu-anchor">
      <button
        className={`ta-icon ${open ? "on" : ""} ${account ? "signed-in" : ""}`}
        title={label}
        aria-label={label}
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        {account ? (
          <span className="ta-avatar">{label.slice(0, 1).toUpperCase()}</span>
        ) : (
          <IconUser size={17} />
        )}
      </button>
      {open && <AccountMenu onClose={() => setOpen(false)} />}
    </div>
  );
}

function AccountMenu({ onClose }: { onClose: () => void }) {
  const t = useT();
  const account = useStore((s) => s.account);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Problem | null>(null);
  const [changing, setChanging] = useState(false);
  const [oldPassword, setOldPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [changed, setChanged] = useState(false);
  // 微信扫码创建的账号一开始没有密码：这里只填新密码就能设一个（服务端允许 old_password 为空）
  const hasPassword = account?.hasPassword !== false;

  const changePassword = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setChanged(false);
    try {
      const info = await api.accountChangePassword(hasPassword ? oldPassword : "", newPassword);
      store.setAccount(info);
      setChanged(true);
      setOldPassword("");
      setNewPassword("");
    } catch (err) {
      setError(toProblem(err));
    } finally {
      setBusy(false);
    }
  };

  if (account) {
    const name = account.nickname?.trim() || (account.wechat ? t("account.wechatName") : account.name);
    return (
      <Popover className="account-menu" onClose={onClose}>
        <div className="am-head">
          <span className="ta-avatar big">{name.slice(0, 1).toUpperCase()}</span>
          <div className="am-head-text">
            <div className="am-name">{name}</div>
            <div className="muted small">{t(account.wechat ? "account.wechat" : "account.local")}</div>
          </div>
        </div>
        <div className="am-actions">
          <button className={`am-item ${changing ? "open" : ""}`} onClick={() => setChanging((c) => !c)}>
            <span className="am-item-text">{t(hasPassword ? "account.change" : "account.setPassword")}</span>
          </button>
          {changing && (
            <form className="acc-form" onSubmit={changePassword}>
              {hasPassword ? (
                <input
                  className="acc-input"
                  type="password"
                  value={oldPassword}
                  onChange={(e) => setOldPassword(e.target.value)}
                  placeholder={t("account.oldPassword")}
                  aria-label={t("account.oldPassword")}
                  disabled={busy}
                />
              ) : (
                <div className="muted small">{t("account.setPasswordHint")}</div>
              )}
              <input
                className="acc-input"
                type="password"
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
                placeholder={t("account.newPassword")}
                aria-label={t("account.newPassword")}
                disabled={busy}
              />
              <button
                className="primary-btn"
                type="submit"
                disabled={busy || newPassword.length < 6 || (hasPassword && oldPassword.length < 6)}
              >
                {t(hasPassword ? "account.savePassword" : "account.setPassword")}
              </button>
              {changed && <div className="muted small">{t("account.passwordChanged")}</div>}
            </form>
          )}
          <button
            className="am-item"
            onClick={() =>
              void api.accountLogout().then(
                () => {
                  store.setAccount(null);
                  onClose();
                },
                (e) => setError(toProblem(e)),
              )
            }
          >
            <span className="am-item-text">{t("account.logout")}</span>
          </button>
        </div>
        {error && <div className="error-box left">{problemText(error)}</div>}
      </Popover>
    );
  }

  return null;
}

export type { AccountInfo };
