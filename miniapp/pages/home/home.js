// 首页：扫码登录电脑 + 同一微信账号下的设备列表。
//
// 扫码 → 先告诉服务端“已扫码”（电脑端马上有反馈）→ 用户确认 → 用新的 wx.login code 确认登录。
// 设备列表来自 /auth/devices：控制码属于这个 openid 对应的账号，所以换手机 / 重装小程序也还是同一份。
const api = require("../../utils/api");

const app = getApp();

Page({
  data: {
    user: null,
    devices: [],
    loading: false,
    launching: "",
    error: "",
  },

  onShow() {
    if (!app.globalData.token) {
      this.goLogin();
      return;
    }
    this.setData({ user: app.globalData.user });
    this.refreshDevices();
  },

  onPullDownRefresh() {
    this.refreshDevices().then(() => wx.stopPullDownRefresh());
  },

  async refreshDevices() {
    const token = app.globalData.token;
    if (!token) {
      this.goLogin();
      return;
    }
    this.setData({ loading: true });
    try {
      const list = await api.devices(token);
      this.setData({
        devices: list.map((d) => ({
          code: d.code,
          key: d.key || "",
          title: d.name || "设备 " + d.code,
          os: d.os || "未知系统",
          online: !!d.online,
        })),
        error: "",
      });
    } catch (err) {
      if (err.status === 401) {
        app.clearSession();
        this.goLogin();
        return;
      }
      this.setData({ error: api.errorText(err) });
    } finally {
      this.setData({ loading: false });
    }
  },

  /** 点设备：向账号服务要一个启动链接，在 web-view 里打开网页控制台 */
  async openControl(e) {
    const code = (e.currentTarget.dataset || {}).code;
    if (!code || this.data.launching) return;
    const token = app.globalData.token;
    if (!token) {
      this.goLogin();
      return;
    }
    this.setData({ launching: code, error: "" });
    try {
      const reply = await api.webLaunch(token, code);
      if (!reply || !reply.url) throw { code: "no_url", message: "服务器没有返回控制页地址" };
      wx.navigateTo({
        url: "/pages/control/control?url=" + encodeURIComponent(reply.url),
        complete: () => this.setData({ launching: "" }),
      });
    } catch (err) {
      this.setData({ launching: "", error: api.errorText(err) });
      if (err && err.code === "web_not_configured") {
        wx.showModal({
          title: "手机控制还没配置",
          content: "管理员需要在账号服务上设置网页控制台地址（NIFE_REMOTE_AUTH_WEB_URL），并部署 client/web。",
          showCancel: false,
        });
      } else {
        wx.showToast({ title: api.errorText(err), icon: "none" });
      }
    }
  },

  logout() {
    wx.showModal({
      title: "退出登录",
      content: "退出后需要重新用微信登录，确认退出？",
      confirmText: "退出",
      success: (res) => {
        if (!res.confirm) return;
        const token = app.globalData.token;
        app.clearSession();
        if (token) api.logout(token).catch(() => {});
        this.goLogin();
      },
    });
  },

  goLogin() {
    if (this._redirecting) return;
    this._redirecting = true;
    wx.redirectTo({
      url: "/pages/login/login",
      complete: () => {
        this._redirecting = false;
      },
    });
  },
});
