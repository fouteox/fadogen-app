#!/usr/bin/env python3
"""Hold one WebSocket through the production proxy and log when it stops echoing.

The client talks to whoami's `/echo` endpoint over the proxy's real HTTPS
listener, verifying the hostname against the bench's issuing root. It sends a
numbered text frame every quarter second and expects it back. Each line of the
log is a JSON object whose `t` is this machine's wall clock, so it compares with
the proxy's own log timestamps.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import socket
import ssl
import struct
import time


def log(output, **event):
    event['t'] = time.time()
    output.write(json.dumps(event) + '\n')
    output.flush()


def receive_exactly(stream, size):
    data = b''
    while len(data) < size:
        chunk = stream.recv(size - len(data))
        if not chunk:
            raise ConnectionError('connection closed by the proxy')
        data += chunk
    return data


def send_text(stream, text):
    payload = text.encode()
    mask = os.urandom(4)
    # A client frame is always masked; the payloads here stay under 126 bytes.
    header = bytes([0x81, 0x80 | len(payload)]) + mask
    stream.sendall(header + bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload)))


def receive_frame(stream):
    first, second = receive_exactly(stream, 2)
    size = second & 0x7F
    if size == 126:
        size = struct.unpack('!H', receive_exactly(stream, 2))[0]
    elif size == 127:
        size = struct.unpack('!Q', receive_exactly(stream, 8))[0]
    payload = receive_exactly(stream, size)
    if first & 0x0F == 0x8:
        raise ConnectionError('close frame received')
    return payload.decode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', required=True, help='Site hostname, sent as SNI and Host')
    parser.add_argument('--root', type=Path, required=True, help='Issuing root to verify the proxy with')
    parser.add_argument('--log', type=Path, required=True)
    parser.add_argument('--stop', type=Path, required=True, help='File whose creation ends the probe')
    parser.add_argument('--limit', type=float, default=600, help='Seconds after which the probe gives up')
    args = parser.parse_args()
    with args.log.open('w') as output:
        context = ssl.create_default_context(cafile=str(args.root))
        context.set_alpn_protocols(['http/1.1'])
        stream = context.wrap_socket(socket.create_connection(('127.0.0.1', 443), timeout=5),
                                     server_hostname=args.host)
        key = base64.b64encode(os.urandom(16)).decode()
        stream.sendall((f'GET /echo HTTP/1.1\r\nHost: {args.host}\r\nUpgrade: websocket\r\n'
                        f'Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n'
                        'Sec-WebSocket-Version: 13\r\n\r\n').encode())
        response = b''
        while b'\r\n\r\n' not in response:
            response += receive_exactly(stream, 1)
        status = response.split(b'\r\n', 1)[0].decode()
        if status.split()[1:2] != ['101']:
            log(output, event='refused', status=status)
            return
        log(output, event='open')
        deadline = time.monotonic() + args.limit
        echoes = 0
        last = None
        try:
            while not args.stop.exists():
                if time.monotonic() >= deadline:
                    log(output, event='limit', echoes=echoes, lastEcho=last)
                    return
                send_text(stream, str(echoes))
                if receive_frame(stream) != str(echoes):
                    raise ConnectionError('unexpected echo')
                echoes += 1
                last = time.time()
                time.sleep(0.25)
        except (OSError, ConnectionError) as error:
            log(output, event='closed', echoes=echoes, lastEcho=last, error=str(error))
            return
        log(output, event='stopped', echoes=echoes, lastEcho=last)


if __name__ == '__main__':
    main()
