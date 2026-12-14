"""所有测试共用的环境：**在 import app.main 之前**把配置定下来（配置在模块加载时读一次）。

放在 conftest 里而不是各测试文件自己设：pytest 按文件名顺序收集，谁先 `import app.main`，
`app.main.store` 就是全局那一份；各文件设各的环境变量会互相踩——比如这个文件设了
`NIFE_REMOTE_AUTH_WEB_URL`、那个文件没设，最后生效的是先 import 的那个，
于是另一个文件的用例莫名其妙地拿到 503。
"""

from __future__ import annotations

import os
import tempfile

_DATA = tempfile.mkdtemp(prefix="nife-auth-test-")
os.environ["NIFE_REMOTE_AUTH_DATA"] = _DATA
os.environ["NIFE_REMOTE_AUTH_DB"] = os.path.join(_DATA, "accounts.json")
os.environ["NIFE_REMOTE_AUTH_DEFAULT_USER"] = ""  # 测试里不要自动建密码账号
os.environ["NIFE_REMOTE_AUTH_WX_MOCK"] = "1"
os.environ["NIFE_REMOTE_AUTH_WX_APPID"] = "wx_test_appid"
os.environ["NIFE_REMOTE_AUTH_WX_SECRET"] = "mock-secret"
os.environ["NIFE_REMOTE_AUTH_WEB_URL"] = "https://console.test"
os.environ["NIFE_REMOTE_LAUNCH_SECRET"] = "test-launch-secret"
# 管理后台（/admin）在测试里是开着的：密码只在本测试会话里用
os.environ["NIFE_REMOTE_AUTH_ADMIN_PASSWORD"] = "test-admin-password"
