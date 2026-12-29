# 眼屏切换本机终端

接 USB 键盘，按 **Ctrl+Alt+F2** 进入 tty2，使用树莓派本机账户登录。
处理完先执行 `exit` 注销，再按 **Ctrl+Alt+F1** 返回眼屏。切换 VT 不会注销原来的登录会话。
SSH 下可分别用 `sudo chvt 2` 和 `sudo chvt 1`。切换显示不改变底盘控制权。

两块 720×720 圆屏都显示同一份终端，画面逆时针旋转 90°，字符区居中为
512×448 像素（64 列、28 行）。键盘和密码输入由 Linux VT 与 getty 处理。
守护进程只读取 tty2 屏幕，不读取键盘事件，也不镜像自动登录的 tty1。

每 5 秒检查 robotd、robot-link 和 eyes-render。服务进入 failed 或约 30 秒内
自动重启至少 3 次，就切入 tty2。手动停止服务不会触发。系统内核卡死、断电或
DSI 驱动本身失效时，用户态终端不可用，保留有线维护口。

## 在实车安装

依赖系统 Python 的 pykms、Pillow，DejaVu Sans Mono、Droid Sans Fallback 字体，
以及现有的 robot-panels、eyes-render 和系统 getty@tty2。先确认有线 SSH 可用。

```sh
sudo install -m644 robot-console.py /usr/local/lib/robot-console.py
sudo install -m644 robot-console.service /etc/systemd/system/robot-console.service
sudo systemctl daemon-reload
sudo systemctl enable --now robot-console
sudo journalctl -u robot-console -b
```

停用并恢复眼屏：

```sh
sudo chvt 1
sudo systemctl disable --now robot-console
sudo systemctl start eyes-render
```
