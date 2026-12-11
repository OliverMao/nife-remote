// 登录页：用微信身份登录（openid），然后进“扫码登录电脑”首页。
//
// 已经有凭证（上次登录过）就先问一下 /auth/me：还有效就直接进首页，过期了就清掉重新登录。
const api = require("../../utils/api");

const app = getApp();

Page({
  data: {
    busy: false,
    error: "",
    baseUrl: app.globalData.baseUrl,
  },

  onShow() {
    this.restore();
  },

  async restore() {
    const token = app.globalData.token || wx.getStorageSync("nife_token");
    if (!token || this._redirecting) return;
    try {
      const reply = await api.me(token);
      app.setSession(token, reply.user);
      this.goHome();
    } catch (err) {
      // 凭证过期 / 被作废：清掉本机的，留在登录页
      if (err.status === 401) app.clearSession();
    }
  },

  async signIn() {
    if (this.data.busy) return;
    this.setData({ busy: true, error: "" });
    try {
      const reply = await api.loginWithWechat();
      app.setSession(reply.token, reply.user);
      this.goHome();
    } catch (err) {
      this.setData({ error: api.errorText(err) });
    } finally {
      this.setData({ busy: false });
    }
  },

  goHome() {
    this._redirecting = true;
    wx.redirectTo({
      url: "/pages/home/home",
      complete: () => {
        this._redirecting = false;
      },
    });
  },
});
