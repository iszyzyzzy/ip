#!/usr/bin/python3
"""维持 EC200A 的 USB 数据连接，不修改模组的持久拨号配置。"""
import os
import re
import select
import sys
import termios
import time
import tty


def command(fd, value, timeout=4):
    termios.tcflush(fd, termios.TCIFLUSH)
    os.write(fd, (value + '\r').encode())
    deadline = time.monotonic() + timeout
    buf = b''
    while select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
        part = os.read(fd, 4096)
        if not part:
            break
        buf += part
        lines = buf.decode('ascii', 'replace').splitlines()
        if 'OK' in lines:
            return lines
        if any('ERROR' in line for line in lines):
            raise RuntimeError(f'{value} 被模组拒绝')
    raise RuntimeError(f'{value} 未收到完整响应')


def online(fd):
    for line in command(fd, 'AT+QNETDEVCTL?'):
        status = re.fullmatch(r'\+QNETDEVCTL:\s*\d+,\s*\d+,\s*\d+,\s*(\d+)', line)
        if status:
            return status[1] == '1'
    raise RuntimeError('无法识别 USB 拨号状态')


def main():
    try:
        fd = os.open(os.environ['CELLULAR_PORT'], os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    except FileNotFoundError:
        return
    try:
        old = termios.tcgetattr(fd)
        try:
            tty.setraw(fd)
            if not any('EC200A' in line for line in command(fd, 'AT+CGMM')):
                raise RuntimeError('配置的端口不是 EC200A AT 口')
            if online(fd):
                return
            command(fd, 'AT+QNETDEVCTL=1,1,1', 15)
            time.sleep(2)
            if not online(fd):
                raise RuntimeError('USB 数据连接尚未就绪，下一轮重试')
            print('4G USB 数据连接已建立')
        finally:
            termios.tcsetattr(fd, termios.TCSANOW, old)
    finally:
        os.close(fd)


if __name__ == '__main__':
    try:
        main()
    except (RuntimeError, OSError) as error:
        sys.exit(str(error))
