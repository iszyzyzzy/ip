"""本机麦克风的唤醒词和单轮提问。"""
import asyncio
from collections import deque
import logging
import os
from pathlib import Path
import re
import time

import numpy as np

log = logging.getLogger("robot-voice")


def capture_device():
    configured = os.getenv("VOICE_CAPTURE_DEVICE")
    if configured:
        return configured
    pcm = Path("/proc/asound/pcm")
    for line in pcm.read_text().splitlines() if pcm.exists() else ():
        match = re.match(r"(\d+)-(\d+):.*\bcapture [1-9]", line)
        if match:
            return "plughw:%d,%d" % tuple(map(int, match.groups()))
    return None


def after_keyword(text, keyword):
    pattern = r"[\s，,。！？!?、]*".join(map(re.escape, keyword))
    match = re.search(pattern, text)
    if match:
        return text[match.end():].lstrip(" ，,。！？!?、：:")


async def listen(keyword, busy, transcribe, respond, acknowledge):
    waiting = False
    armed_until = 0
    threshold = float(os.getenv("VOICE_WAKE_RMS", "0.009"))
    while True:
        device = capture_device()
        if not device:
            if not waiting:
                log.info("等待录音设备，唤醒词=%s", keyword)
            waiting = True
            await asyncio.sleep(3)
            continue
        waiting = False
        proc = None
        try:
            proc = await asyncio.create_subprocess_exec(
                "arecord", "-q", "-D", device, "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1",
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
            # 保留起音前的 200 ms，避免能量门限切掉唤醒词首字。
            lead = deque(maxlen=2)
            frames = []
            quiet = 0
            while True:
                raw = await asyncio.wait_for(proc.stdout.readexactly(3200), 4)
                if busy():
                    frames.clear()
                    lead.clear()
                    quiet = armed_until = 0
                    continue
                samples = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768
                voiced = np.sqrt(np.mean(samples * samples)) >= threshold
                if not frames and not voiced:
                    lead.append(raw)
                    continue
                if not frames:
                    armed = time.monotonic() < armed_until
                    frames.extend(lead)
                    lead.clear()
                frames.append(raw)
                quiet = 0 if voiced else quiet + 1
                if quiet < 8 and len(frames) < 200:
                    continue
                text = await transcribe(b"".join(frames))
                frames.clear()
                quiet = 0
                if not text or busy():
                    continue
                question = after_keyword(text, keyword)
                if question is not None or armed:
                    # 提示音和回答都不能回灌给识别器。听完提示音再开始八秒倒计时。
                    proc.terminate()
                    await proc.communicate()
                    armed_until = 0
                    if question is not None:
                        await acknowledge()
                    if question == "":
                        armed_until = time.monotonic() + 8
                        log.info("已播放唤醒音，等待提问")
                    else:
                        await respond(question or text)
                    break
        except (OSError, asyncio.IncompleteReadError, asyncio.TimeoutError) as err:
            log.warning("录音设备暂不可用 %s：%s", device, err)
        except Exception:
            log.exception("本机语音对话失败")
        finally:
            if proc and proc.returncode is None:
                proc.kill()
                await proc.communicate()
        if not armed_until:
            await asyncio.sleep(1)
