"""车载中文语音对话。机器人动作与语音对话独立。"""
from contextlib import asynccontextmanager
import asyncio
import itertools
import logging
import os
import dialogue
import time
from pathlib import Path

from aiohttp import ClientSession, ClientTimeout, WSMsgType, web
import numpy as np
import sherpa_onnx as sherpa
from paddle_voice import PaddleVoice
import remote_tts
import wake

log = logging.getLogger("robot-voice")


def load_models(models):
    asr = models / "paraformer"
    model = sherpa.OnlineRecognizer.from_paraformer(
        tokens=str(asr / "tokens.txt"), encoder=str(asr / "encoder.int8.onnx"),
        decoder=str(asr / "decoder.int8.onnx"), num_threads=2)
    tts = models / "kokoro-multi-lang-v1_1"
    kokoro = sherpa.OfflineTtsKokoroModelConfig(
        model=str(tts / "model.onnx"), voices=str(tts / "voices.bin"),
        tokens=str(tts / "tokens.txt"), data_dir=str(tts / "espeak-ng-data"),
        lexicon=f"{tts}/lexicon-us-en.txt,{tts}/lexicon-zh.txt")
    voice = sherpa.OfflineTts(sherpa.OfflineTtsConfig(
        model=sherpa.OfflineTtsModelConfig(kokoro=kokoro, num_threads=3),
        rule_fsts=",".join(str(tts / f) for f in ("phone-zh.fst", "date-zh.fst", "number-zh.fst"))))
    return model, voice


def recognize(model, stream, samples, final=False):
    stream.accept_waveform(16000, samples)
    if final:
        stream.input_finished()
    while model.is_ready(stream):
        model.decode_stream(stream)
    return model.get_result(stream).strip()


@asynccontextmanager
async def playback(client, ws, hello, rate):
    if ws is None:
        proc = await asyncio.create_subprocess_exec(
            str(Path(__file__).resolve().with_name("robot-voice-play")), str(rate),
            stdin=asyncio.subprocess.PIPE)
        async def write_pcm(data):
            proc.stdin.write(data)
            await proc.stdin.drain()
        try:
            yield write_pcm
            proc.stdin.close()
            if await asyncio.wait_for(proc.wait(), 90):
                raise RuntimeError("robotd 音频播放失败")
        finally:
            if proc.returncode is None:
                proc.kill()
                await proc.wait()
        return
    if hello.get("playback") == "stream":
        await ws.send_json({"rate": rate})
        yield ws.send_bytes
        await ws.send_json({"audio_end": True})
        result = await ws.receive_str(timeout=90)
    else:
        async with client.ws_connect("http://127.0.0.1:8080/talk") as speaker:
            await speaker.send_json({"token": hello["token"], "rate": rate})
            if await speaker.receive_str(timeout=10) != "ready":
                raise RuntimeError("音响未就绪")
            yield speaker.send_bytes
            await speaker.send_str("end")
            result = await speaker.receive_str(timeout=90)
    if result != "completed":
        raise RuntimeError("播放失败：" + result)


def create_app(models):
    model, voice = load_models(models)
    mandarin = PaddleVoice(models)
    remote = {"deepseek": (remote_tts.deepseek, 24000), "xfyun": (remote_tts.xfyun, 16000),
              "doubao": (remote_tts.doubao, 24000)}
    settings = dialogue.Settings(Path(__file__).with_name("dialogue.json"))
    turns = itertools.count(1)
    lock = asyncio.Lock()

    decode_lock = asyncio.Lock()

    async def decode(stream, samples, final=False):
        async with decode_lock:
            return await asyncio.to_thread(recognize, model, stream, samples, final)

    async def answer_turn(text, backend, hello, ws, turn):
        config = settings.data
        start = time.monotonic()
        async with ClientSession(timeout=ClientTimeout(total=75)) as client:
            rate = voice.sample_rate if backend == "local" else remote[backend][1]
            queue = asyncio.Queue(maxsize=8)

            async def generate():
                try:
                    return await dialogue.sentences(dialogue.deltas(client, config, text), ws, queue)
                except Exception as err:
                    await queue.put(err)

            async def next_sentence():
                item = await queue.get()
                if isinstance(item, Exception):
                    raise item
                return item

            reader = asyncio.create_task(generate())
            try:
                sentence = await next_sentence()
                async with playback(client, ws, hello, rate) as write:
                    first = True

                    async def send_pcm(pcm):
                        nonlocal first
                        if first:
                            log.info("轮次=%s 提问定稿至首包音频=%.3fs", turn, time.monotonic() - start)
                            first = False
                        await write(pcm)

                    while sentence is not None:
                        await speak(client, backend, config["voices"][backend], sentence, send_pcm)
                        sentence = await next_sentence()
                log.info("轮次=%s 回答=%s", turn, await reader)
            finally:
                reader.cancel()
                await asyncio.gather(reader, return_exceptions=True)

    def local_samples(sentence, speaker=""):
        samples = None if speaker else mandarin.generate(sentence)
        if samples is None:
            samples = voice.generate(sentence, sid=int(speaker or 3)).samples
        return (np.clip(samples, -1, 1) * 32767).astype("<i2").tobytes()

    async def speak(client, backend, speaker, sentence, send_pcm):
        if backend != "local":
            received = False
            async for pcm in remote[backend][0](client, sentence, speaker):
                await send_pcm(pcm)
                received = True
            if not received:
                raise RuntimeError(f"{backend} 未返回音频")
            return
        pcm = await asyncio.to_thread(local_samples, sentence, speaker)
        for offset in range(0, len(pcm), 4096):
            await send_pcm(pcm[offset:offset + 4096])

    async def configure(request):
        if "Origin" in request.headers:
            raise web.HTTPForbidden()
        ws = web.WebSocketResponse(max_msg_size=16384)
        await ws.prepare(request)
        try:
            msg = await ws.receive_json(timeout=5)
            if "settings" in msg:
                settings.save(msg["settings"], voice.num_speakers)
            await ws.send_json(dict(settings.public(), speakers=voice.num_speakers))
        except (KeyError, TypeError, ValueError, OSError) as err:
            await ws.send_json({"error": str(err)})
        await ws.close()
        return ws

    async def converse(request):
        ws = web.WebSocketResponse(max_msg_size=65536, heartbeat=15)
        await ws.prepare(request)
        if lock.locked():
            await ws.send_json({"error": "已有语音对话正在进行"})
            await ws.close()
            return ws
        async with lock:
            turn = next(turns)
            stage = "识别"
            started = time.monotonic()
            try:
                hello = await ws.receive_json(timeout=5)
                backend = hello.get("tts") or "local"
                if backend != "local" and backend not in remote:
                    raise ValueError("未知的语音合成后端")
                if backend == "doubao":
                    remote_tts.required("DOUBAO_API_KEY")
                if backend == "xfyun":
                    for name in ("XFYUN_APP_ID", "XFYUN_API_KEY", "XFYUN_API_SECRET"):
                        remote_tts.required(name)
                stream = model.create_stream()
                await ws.send_str("ready")
                count = 0
                partial = ""
                while True:
                    msg = await ws.receive(timeout=15)
                    if msg.type == WSMsgType.TEXT and msg.data == "end":
                        break
                    if msg.type != WSMsgType.BINARY:
                        return ws
                    count += len(msg.data)
                    if count > 16000 * 2 * 60 or len(msg.data) % 2:
                        raise ValueError("每次最多说 60 秒，输入需为 PCM16")
                    samples = np.frombuffer(msg.data, dtype="<i2").astype(np.float32) / 32768
                    current = await decode(stream, samples)
                    if current and current != partial:
                        partial = current
                        await ws.send_json({"partial": current})
                # 补齐流式编码器的右侧上下文，保留最后一个音节。
                text = await decode(stream, np.zeros(12800, np.float32), True)
                log.info("轮次=%s 识别=%s 录音=%.2fs", turn, text, count / 32000)
                if not text:
                    raise ValueError("没有识别到语音")
                await ws.send_json({"transcript": text})
                stage = "回答及播报"
                await answer_turn(text, backend, hello, ws, turn)
                log.info("轮次=%s 播放完成 总耗时=%.2fs", turn, time.monotonic() - started)
                await ws.send_json({"done": True})
            except Exception as error:
                log.warning("轮次=%s 阶段=%s 错误=%s", turn, stage, error)
                if not ws.closed:
                    await ws.send_json({"error": f"{stage}：{error}"})
            finally:
                await ws.close()
        return ws

    async def listener(app):
        async def respond(text):
            if not lock.locked():
                async with lock:
                    await answer_turn(text, settings.data["tts"], {}, None, next(turns))

        # 本地预合成，不让唤醒回应等待云端往返。
        greeting = await asyncio.to_thread(local_samples, "嗨！")

        async def acknowledge():
            async with lock:
                async with playback(None, None, {}, voice.sample_rate) as send_pcm:
                    await send_pcm(greeting)

        task = asyncio.create_task(wake.listen(lambda: settings.data["wake_word"], lock.locked,
                                               model.create_stream, decode, respond, acknowledge))
        try:
            yield
        finally:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)

    app = web.Application()
    app.cleanup_ctx.append(listener)
    app.router.add_get("/voice", converse)
    app.router.add_get("/settings", configure)
    return app


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s")
    web.run_app(create_app(Path(os.getenv("VOICE_MODELS", "models"))), host="127.0.0.1",
                port=8091, access_log=None, handler_cancellation=True)
