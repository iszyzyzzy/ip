# 车载中文语音对话

桌面客户端进入「配置 → AI 语音设置」，取得控制后保存到车端。设置在下一轮问答生效。对话接口填写完整的 OpenAI 兼容 `chat/completions` URL，需要支持 SSE 并返回 `choices[0].delta.content`。私有模型或带知识库的问答服务从树莓派访问，检索在该服务内完成。

车端保存 `dialogue.json`（权限 0600），客户端只读取是否已设密钥。同地址留空保留原密钥，换地址时须重新填写。默认 DeepSeek 地址可使用 `DEEPSEEK_API_KEY`；它不会被带到私有服务。

从 HTTPS 遥控器点「语音对话」，说完点「说完了」。浏览器将 16 kHz 单声道 PCM 发到遥控网关的 `/voice`。网关校验访问凭据后转发到本机 8091。Paraformer 流式识别中英文，配置的问答服务接收本轮识别文本，本地合成回答，通过既有音响通道播放。每次对话独立，音量沿用网页音量条。

实机目录为 `~/robot-voice`，Python 环境安装 `sherpa-onnx==2.0.3`、`numpy` 和 `aiohttp>=3.12,<4`。

- 从 [流式 Paraformer 模型](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-paraformer-bilingual-zh-en) 下载 `encoder.int8.onnx`、`decoder.int8.onnx` 和 `tokens.txt` 到 `models/paraformer/`。
- 将 [Kokoro v1.1 中文模型包](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-multi-lang-v1_1.tar.bz2) 解压到 `models/`，保留 `kokoro-multi-lang-v1_1/` 目录和其中的词典。Kokoro 音色为普通话女声 zf_001。回答按句合成，第一句就绪即开始播放。

普通话、英语及混合句使用 PaddleSpeech FastSpeech2 Mix 的 174 号说话人与 HiFi-GAN。英文使用 CMU 发音词典，短大写缩写及词典外单词按字母读。遇到模型音素表无法表示的句子才使用 Kokoro。安装 `onnxruntime`、`pypinyin==0.55.0`、`cn2an`、`cmudict`，将官方 [FastSpeech2](https://paddlespeech.cdn.bcebos.com/t2s/chinse_english_mixed/models/fastspeech2_mix_onnx_0.2.0.zip) 和 [HiFi-GAN](https://paddlespeech.cdn.bcebos.com/Parakeet/released_models/hifigan/hifigan_csmsc_onnx_0.2.0.zip) 压缩包直接解压到 `models/`。

复制本目录的 service.py、dialogue.py、wake.py、paddle_voice.py 和 remote_tts.py，安装 systemd 单元并启用。

在树莓派上用 `sudoedit /etc/robot-voice.env` 填写：

```ini
DEEPSEEK_API_KEY=
DEEPSEEK_MODEL=deepseek-flash
```

凭据文件由 root 持有，权限 0600。修改后运行 `sudo systemctl restart robot-voice`。用 `journalctl -u robot-voice -f -o cat` 查看每轮识别文本、模型回答、播放完成或失败阶段。

在客户端「AI 语音设置 → 语音合成服务」选择车载本地、DeepSeek、豆包 TTS 3.0 或讯飞。各服务分别保存音色，下一轮现场回答生效。本地可选自动或指定 Kokoro 编号，云端填写账号已开通的音色 ID。识别在车上完成，远程合成只发送回答文本。环境变量用于初始化音色，保存后以车端配置为准。DeepSeek 复用 `DEEPSEEK_API_KEY`，可用 `DEEPSEEK_TTS_VOICE` 指定 stella 或 tide。讯飞需在车端 `/etc/robot-voice.env` 配置下列变量，修改环境变量后重启 robot-voice。安装服务时将 remote_tts.py 放在 service.py 同目录。

```ini
XFYUN_APP_ID=
XFYUN_API_KEY=
XFYUN_API_SECRET=
XFYUN_VOICE=xiaoyan
```

豆包 TTS 3.0 使用车端的 `DOUBAO_API_KEY`，默认音色为团子（`multi_female_tuanzi_v3_uranus_bigtts`），可通过 `DOUBAO_VOICE` 指定账号已开通的音色。讯飞免费版使用同一接口，`XFYUN_VOICE` 填当前应用已开通的发音人。

## 车载唤醒

在「AI 语音设置」填写唤醒词并保存，留空关闭唤醒。保存后无需重启，客户端断开后仍按车端设置运行。首次配置前使用 `VOICE_WAKE_WORD`。默认选择第一块有录音通道的 ALSA 设备；可用 `VOICE_CAPTURE_DEVICE` 指定设备。无设备时每三秒重新枚举。

- 连说“你好机器人，现在几点了”：只将唤醒词后面的“现在几点了”送进对话接口，直接回答。
- 只说“你好机器人”：播放本地预合成的“嗨！”，播完重新开麦，八秒内开始提问。播放提示和回答时停录，避免扬声器回灌。

录音按 100 ms 分块送入 Paraformer，保留起音前 200 ms，静音约 0.8 秒定稿。模型边生成、车端边分句合成，有首包就播放。日志中的“提问定稿至首包音频”不含末尾静音和扬声器缓冲。

安装时将 wake.py 放在 service.py 旁边，并将 robot-wan 的 `robot-voice-play` 可执行文件安装到同一目录。它通过本机 robotd 的 PlayAudio 流式播放回答；启用了 robotd API 鉴权时，语音服务环境需提供对应的 ROBOTD_API_TOKEN。
