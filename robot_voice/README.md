# 车载中文语音对话

桌面客户端连接机器人后，在底部操作栏点「AI 对话」，选「开始说话」，说完点「说完了」。客户端使用设置中选定的麦克风，每轮最多 60 秒。识别文字和回答显示在对话框内，车端 robot-link 将逐句合成的语音送入 robotd 混音器。客户端与车端通过当前 WebRTC 会话的有序通道 voice.v1 通信。

从 HTTPS 遥控器点「语音对话」，说完点「说完了」。浏览器将 16 kHz 单声道 PCM 发到遥控网关的 `/voice`。网关校验访问凭据后转发到本机 8091。Paraformer 流式识别中英文，DeepSeek 接收本轮识别文本，本地合成回答，通过既有音响通道播放。每次对话独立，音量沿用网页音量条。

实机目录为 `~/robot-voice`，Python 环境安装 `sherpa-onnx==2.0.3`、`numpy` 和 `aiohttp>=3.12,<4`。

- 从 [流式 Paraformer 模型](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-paraformer-bilingual-zh-en) 下载 `encoder.int8.onnx`、`decoder.int8.onnx` 和 `tokens.txt` 到 `models/paraformer/`。
- 将 [Kokoro v1.1 中文模型包](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-multi-lang-v1_1.tar.bz2) 解压到 `models/`，保留 `kokoro-multi-lang-v1_1/` 目录和其中的词典。Kokoro 音色为普通话女声 zf_001。回答按句合成，第一句就绪即开始播放。

普通话、英语及混合句使用 PaddleSpeech FastSpeech2 Mix 的 174 号说话人与 HiFi-GAN。英文使用 CMU 发音词典，短大写缩写及词典外单词按字母读。遇到模型音素表无法表示的句子才使用 Kokoro。安装 `onnxruntime`、`pypinyin==0.55.0`、`cn2an`、`cmudict`，将官方 [FastSpeech2](https://paddlespeech.cdn.bcebos.com/t2s/chinse_english_mixed/models/fastspeech2_mix_onnx_0.2.0.zip) 和 [HiFi-GAN](https://paddlespeech.cdn.bcebos.com/Parakeet/released_models/hifigan/hifigan_csmsc_onnx_0.2.0.zip) 压缩包直接解压到 `models/`。

复制本目录的 service.py 和 paddle_voice.py，安装 systemd 单元并启用。

在树莓派上用 `sudoedit /etc/robot-voice.env` 填写：

```ini
DEEPSEEK_API_KEY=
DEEPSEEK_MODEL=deepseek-flash
```

凭据文件由 root 持有，权限 0600。修改后运行 `sudo systemctl restart robot-voice`。用 `journalctl -u robot-voice -f -o cat` 查看每轮识别文本、模型回答、播放完成或失败阶段。

桌面客户端的「AI 对话 → 合成后端」可选择车载本地、DeepSeek、豆包 TTS 3.0 或讯飞，选择会保存在当前客户端。识别仍在车上完成，远程合成只发送回答文本，返回的 PCM 按句流入车端混音器。DeepSeek 复用现有的 `DEEPSEEK_API_KEY`，可用 `DEEPSEEK_TTS_VOICE` 指定 stella 或 tide。讯飞需在车端 `/etc/robot-voice.env` 配置下列变量，发音人应已在该应用开通。修改后重启 robot-voice。安装服务时将 remote_tts.py 放在 service.py 同目录。

```ini
XFYUN_APP_ID=
XFYUN_API_KEY=
XFYUN_API_SECRET=
XFYUN_VOICE=xiaoyan
```

豆包 TTS 3.0 使用车端的 `DOUBAO_API_KEY`，默认音色为团子（`multi_female_tuanzi_v3_uranus_bigtts`），可通过 `DOUBAO_VOICE` 指定账号已开通的音色。讯飞免费版使用同一接口，`XFYUN_VOICE` 填当前应用已开通的发音人。

## 车载唤醒

在 `/etc/robot-voice.env` 设置 `VOICE_WAKE_WORD=你好机器人`，运行 `systemctl enable --now robot-voice`；修改已有服务的配置后需重启。监听由 robot-voice 管理，无需连接遥控客户端。默认选择第一块有录音通道的 ALSA 设备；可用 `VOICE_CAPTURE_DEVICE` 指定设备。无设备时每三秒重新枚举。

可以直接说“你好机器人，现在几点了”，也可以先说唤醒词，停顿后在八秒内开始提问。停顿约 0.8 秒视为一句结束。环境声音在车上识别，只有唤醒后的提问文本进入对话接口。自主回答使用讯飞合成和车端配置的发音人，播放完毕恢复监听。

安装时将 wake.py 放在 service.py 旁边，并将 robot-wan 的 `robot-voice-play` 可执行文件安装到同一目录。它通过本机 robotd 的 PlayAudio 流式播放回答；启用了 robotd API 鉴权时，语音服务环境需提供对应的 ROBOTD_API_TOKEN。
