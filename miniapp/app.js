// 小程序全局状态：登录凭证和账号信息（存在本地缓存里，退出时清掉）。
const { BASE_URL, STORAGE_TOKEN, STORAGE_USER } = require("./config");

App({
  globalData: {
    baseUrl: BASE_URL,
    token: "",
    user: null,
  },

  onLaunch() {
    this.globalData.token = wx.getStorageSync(STORAGE_TOKEN) || "";
    this.globalData.user = wx.getStorageSync(STORAGE_USER) || null;
  },

  setSession(token, user) {
    this.globalData.token = token || "";
    this.globalData.user = user || null;
    wx.setStorageSync(STORAGE_TOKEN, this.globalData.token);
    wx.setStorageSync(STORAGE_USER, this.globalData.user);
  },

  clearSession() {
    this.globalData.token = "";
    this.globalData.user = null;
    wx.removeStorageSync(STORAGE_TOKEN);
    wx.removeStorageSync(STORAGE_USER);
  },
});
