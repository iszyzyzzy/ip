import asyncio
import tempfile
import unittest
from pathlib import Path

from aiohttp import ClientSession, web
from aiohttp.test_utils import TestServer

from dialogue import Settings, deltas, sentences
from wake import after_keyword


class DialogueTest(unittest.IsolatedAsyncioTestCase):
    def test_wake_boundary(self):
        self.assertEqual(after_keyword("你好，机器人！几点了", "你好机器人"), "几点了")
        self.assertEqual(after_keyword("你好机器人。", "你好机器人"), "")
        self.assertIsNone(after_keyword("几点了", "你好机器人"))

    def test_voice_and_wake_settings(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Settings(Path(tmp) / "dialogue.json")
            cfg.save(dict(cfg.public(), wake_word=" 你好小鱼 ", voices={"local": "0", "xfyun": "test"}), 4)
            cfg = Settings(cfg.path)
            self.assertEqual(cfg.public()["wake_word"], "你好小鱼")
            self.assertEqual(cfg.public()["voices"]["xfyun"], "test")
            with self.assertRaises(ValueError):
                cfg.save(dict(cfg.public(), voices={"local": "4"}), 4)
            cfg.save(dict(cfg.public(), wake_word=""), 4)
            self.assertEqual(Settings(cfg.path).public()["wake_word"], "")

    def test_key_stays_with_endpoint(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Settings(Path(tmp) / "dialogue.json")
            cfg.save(dict(cfg.public(), key="test"))
            self.assertNotIn("key", cfg.public())
            cfg.save(cfg.public())
            self.assertTrue(Settings(cfg.path).public()["has_key"])
            cfg.save(dict(cfg.public(), url="http://localhost/v1/chat/completions"))
            self.assertFalse(cfg.public()["has_key"])

    async def test_first_sentence_precedes_end(self):
        first = asyncio.Event()

        async def chat(request):
            body = await request.json()
            self.assertTrue(body["stream"])
            self.assertNotIn("thinking", body)
            reply = web.StreamResponse(headers={"Content-Type": "text/event-stream"})
            await reply.prepare(request)
            await reply.write('data: {"choices":[{"delta":{"content":"你好。"}}]}\n\n'.encode())
            # 模型在首句进入播报队列后才给尾句。
            await asyncio.wait_for(first.wait(), 2)
            await reply.write('data: {"choices":[{"delta":{"content":"欢迎"}}]}\n\ndata: [DONE]\n\n'.encode())
            return reply

        app = web.Application()
        app.router.add_post("/chat", chat)
        async with TestServer(app) as server, ClientSession() as client:
            cfg = dict(url=str(server.make_url("/chat")), key="", model="test", prompt="")
            queue = asyncio.Queue()
            reader = asyncio.create_task(sentences(deltas(client, cfg, "早上好"), None, queue))
            self.assertEqual(await asyncio.wait_for(queue.get(), 2), "你好。")
            first.set()
            self.assertEqual(await reader, "你好。欢迎")
            self.assertEqual(await queue.get(), "欢迎")
            self.assertIsNone(await queue.get())
