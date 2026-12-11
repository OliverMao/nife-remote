// 微信扫电脑上的小程序码后打开的页面：
// 小程序码的 scene 就是登录票据（32 个字符），这里先告诉电脑“已扫码”，用户点确认后再 wx.login 换 openid。
const api = require("../../utils/api");

const app = getApp();

function readScene(options) {
  // 微信小程序码：onLoad(options) 里的 scene 可能是 URL 编码过的
  let raw = (options && (options.scene || options.q)) || "";
  try {
    raw = decodeURIComponent(raw);
  } catch (e) {
    // 保持原样
  }
  raw = String(raw).trim();
  return /^[A-Za-z0-9_-]{8,64}$/.test(raw) ? raw : "";
}

Page({
  data: {
    baseUrl: app.globalData.baseUrl,
    scene: "",
    loading: true,
    busy: false,
    error: "",
    client: "",
    done: false,
    canceled: false,
  },

  onLoad(options) {
    const scene = readScene(options);
    if (!scene) {
      this.setData({ loading: false, error: "没有拿到登录票据，请回到电脑刷新小程序码后重试" });
      return;
    }
    this.setData({ scene });
    this.markScanned();
  },

  async markScanned() {
    try {
      const reply = await api.scan(this.data.scene);
      this.setData({ client: (reply && reply.client) || "", loading: false, error: "" });
    } catch (err) {
      this.setData({ loading: false, error: api.errorText(err) });
    }
  },

  async confirm() {
    if (this.data.busy || this.data.done) return;
    this.setData({ busy: true, error: "" });
    try {
      const reply = await api.confirm(this.data.scene);
      if (reply && reply.token && reply.user) app.setSession(reply.token, reply.user);
      this._finished = true;
      this.setData({ done: true, busy: false });
      wx.showToast({ title: "登录成功", icon: "success" });
      setTimeout(() => wx.reLaunch({ url: "/pages/home/home" }), 900);
    } catch (err) {
      this.setData({ busy: false, error: api.errorText(err) });
    }
  },

  async cancel() {
    if (this.data.busy) return;
    this.setData({ busy: true });
    try {
      await api.cancel(this.data.scene);
    } catch (e) {
      // 过期 / 已经确认过都无所谓，页面照样显示取消
    }
    this._finished = true;
    this.setData({ canceled: true, busy: false });
    setTimeout(() => wx.reLaunch({ url: "/pages/home/home" }), 800);
  },

  goHome() {
    wx.reLaunch({ url: app.globalData.token ? "/pages/home/home" : "/pages/login/login" });
  },

  onUnload() {
    // 用户直接返回 / 关掉页面：不要让电脑一直等
    if (!this._finished && this.data.scene) api.cancel(this.data.scene).catch(() => {});
  },
});
