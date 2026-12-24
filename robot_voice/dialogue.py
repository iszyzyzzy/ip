"""车端问答配置及 OpenAI 兼容的流式对话。"""
import json
import os
from pathlib import Path
from urllib.parse import urlsplit

DEFAULT_URL = "https://api.deepseek.com/chat/completions"
DEFAULT_PROMPT = "用简短自然的中文口语回答，不使用 Markdown。"


class Settings:
    def __init__(self, path):
        self.path = Path(path)
        self.data = dict(url=DEFAULT_URL, model=os.getenv("DEEPSEEK_MODEL", "deepseek-flash"),
                         prompt=DEFAULT_PROMPT, tts="xfyun", key="",
                         wake_word=os.getenv("VOICE_WAKE_WORD", "").strip(),
                         voices={"xfyun": os.getenv("XFYUN_VOICE", "xiaoyan"),
                                 "deepseek": os.getenv("DEEPSEEK_TTS_VOICE", "stella"),
                                 "doubao": os.getenv("DOUBAO_VOICE") or "multi_female_tuanzi_v3_uranus_bigtts",
                                 "local": ""})
        if self.path.exists():
            self.data.update(json.loads(self.path.read_text()))

    def public(self):
        data = self.data.copy()
        data["has_key"] = bool(data.pop("key"))
        data["voices"] = self.data["voices"].copy()
        return data

    def save(self, values, speakers=0):
        url = values["url"].strip()
        parsed = urlsplit(url)
        if parsed.scheme not in ("http", "https") or not parsed.hostname or parsed.username or parsed.query:
            raise ValueError("请填写完整的 HTTP(S) 对话接口地址，密钥单独填写")
        model = values["model"].strip()
        if not model or values["tts"] not in ("local", "xfyun", "deepseek", "doubao"):
            raise ValueError("请检查模型名称和合成后端")
        # 环境中的云端密钥只给原服务；切换地址不继承上个服务的凭据。
        key = values.get("key", "").strip()
        if not key and url == self.data["url"] and not values.get("clear_key"):
            key = self.data["key"]
        data = dict(url=url, model=model, tts=values["tts"], prompt=values["prompt"].strip(), key=key)
        keyword = values.get("wake_word", self.data["wake_word"])
        if not isinstance(keyword, str) or len(keyword.strip()) > 32:
            raise ValueError("唤醒词最多 32 个字符")
        data["wake_word"] = keyword.strip()
        voices = values.get("voices", {})
        if not isinstance(voices, dict):
            raise ValueError("音色设置格式不正确")
        data["voices"] = self.data["voices"].copy()
        for provider, value in voices.items():
            if provider not in data["voices"] or not isinstance(value, str) or len(value) > 128:
                raise ValueError("音色设置无效")
            value = value.strip()
            if provider == "local":
                if value and (not value.isdecimal() or int(value) >= speakers):
                    raise ValueError("本地音色编号超出可选范围")
            elif not value or not value.isprintable():
                raise ValueError("请填写云端音色 ID")
            data["voices"][provider] = value
        tmp = self.path.with_suffix(".tmp")
        with open(tmp, "w", encoding="utf-8", opener=lambda p, f: os.open(p, f, 0o600)) as f:
            json.dump(data, f, ensure_ascii=False)
        tmp.replace(self.path)
        self.data = data


async def deltas(client, config, text):
    messages = []
    if config["prompt"]:
        messages.append({"role": "system", "content": config["prompt"]})
    messages.append({"role": "user", "content": text})
    payload = dict(model=config["model"], messages=messages, stream=True, max_tokens=256)
    key = config["key"]
    if config["url"] == DEFAULT_URL:
        payload["thinking"] = {"type": "disabled"}
        key = key or os.getenv("DEEPSEEK_API_KEY")
        if not key:
            raise ValueError("尚未配置 DeepSeek 密钥")
    headers = {"Authorization": "Bearer " + key} if key else {}
    async with client.post(config["url"], json=payload, headers=headers, allow_redirects=False) as response:
        if response.status != 200:
            raise ValueError(f"对话接口 HTTP {response.status}")
        async for raw in response.content:
            if not raw.startswith(b"data:"):
                continue
            line = raw[5:].strip()
            if line == b"[DONE]":
                break
            event = json.loads(line)
            if "error" in event:
                raise ValueError("对话接口返回错误")
            if choices := event.get("choices"):
                if piece := choices[0].get("delta", {}).get("content"):
                    yield piece


async def sentences(source, ws, queue):
    answer = pending = ""
    async for delta in source:
        answer += delta
        if ws is not None:
            await ws.send_json({"answer": answer})
        for char in delta:
            pending += char
            if char in "。！？!?；;\n" or (len(pending) >= 9 and char in "，,：:") or len(pending) >= 64:
                if pending.strip():
                    await queue.put(pending.strip())
                pending = ""
    if pending.strip():
        await queue.put(pending.strip())
    if not answer.strip():
        raise ValueError("模型未返回流式回答")
    await queue.put(None)
    return answer
