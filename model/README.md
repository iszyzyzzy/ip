# IP 机器人 · 冰蓝外壳

在 Blender 5.3 打开 [IP-Shell.blend](IP-Shell.blend)，用材质预览查看发梢渐变和眼睛。耳机默认隐藏，点大纲中「可选 · 耳机」一行的眼睛图标即可试戴，出图时同步打开相机图标。

[正面](front.png) · [斜前](portrait.png) · [背面](back.png) · [戴耳机](headset.png)

[IP-Shell.glb](IP-Shell.glb) 只包含无耳机版外观。头部、两臂和车轮沿用[姿态模型](../client/姿态映射.md)的关节名称和轴向，原点按造型比例设置。眼睛由项目七层画稿合成为静态贴图。接入客户端前，需要对齐实机轴心、处理子网格拾取和动态眼屏。

侧背轮廓按正视分件图和早期概念图补形。模型按展示需求分组，尺寸为估算值；打印前还需要根据装配体验证分缝、壁厚、安装位和运动间隙。

## 从源文件重建

在仓库根目录用独立的 Blender 后台进程运行以下命令。会重建本目录下的模型和渲染图，手动修改的版本请另存。

```sh
blender -b --factory-startup --python-exit-code 1 -P model/build.py
```
