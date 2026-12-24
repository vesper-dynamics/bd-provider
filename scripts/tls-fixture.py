"""Serve one synthetic HTTPS stream on loopback for provider::https tests."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import ssl
import subprocess


class Endpoint(BaseHTTPRequestHandler):
    def do_POST(self):
        assert self.path == "/api/v1/chat/completions"
        assert self.headers.get_all("Authorization") == ["Bearer SYNTHETIC"]
        assert self.headers["Content-Type"] == "application/json"
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert request["model"] == "example"
        assert json.loads(request["messages"][1]["content"]) == dict(
            request='quote " 🦀 \\ path\n@file', observations=[], receipts=[])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(b'data: {"choices":[{"delta":{"content":"verified"},"finish_reason":"stop"}]}\n\n')
        self.wfile.write(b'data: [DONE]\n\n')


subprocess.run(["/usr/bin/openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
                "-days", "1", "-keyout", "key.pem", "-out", "cert.pem"], check=True,
               stderr=subprocess.DEVNULL)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("cert.pem", "key.pem")
with HTTPServer(("127.0.0.1", 0), Endpoint) as server:
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.timeout = 10
    print(server.server_port, flush=True)
    server.handle_request()
