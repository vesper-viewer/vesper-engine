# SPDX-License-Identifier: MPL-2.0
"""A volatile store for the standalone region's OfflineMessageModule."""

import sqlite3
import sys
import xml.etree.ElementTree as ET
from http.server import BaseHTTPRequestHandler, HTTPServer
from uuid import UUID

pending = {}


class Store(BaseHTTPRequestHandler):
    def do_POST(self):
        body = ET.fromstring(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/SaveMessage/":
            recipient = UUID(body.findtext("toAgentID"))
            pending.setdefault(recipient, []).append(body)
            reply = ET.Element("boolean")
            reply.text = "true"
        elif self.path == "/RetrieveMessages/":
            recipient = UUID("".join(body.itertext()).strip())
            reply = ET.Element("ArrayOfGridInstantMessage")
            reply.extend(pending.get(recipient, []))
        else:
            self.send_error(404)
            return
        data = ET.tostring(reply)
        self.send_response(200)
        self.send_header("Content-Type", "text/xml")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        if self.path == "/RetrieveMessages/":
            pending.pop(recipient, None)
            print(f"Retrieved {len(reply)} for {recipient}", flush=True)


if __name__ == "__main__":
    a, b = sys.argv[1:]
    with sqlite3.connect("friends.db") as db:
        db.executemany(
            "INSERT INTO Friends (PrincipalID, Friend, Flags) VALUES (?, ?, 1)",
            [(a, b), (b, a)],
        )
    with HTTPServer(("127.0.0.1", 9010), Store) as server:
        print("Ready", flush=True)
        server.serve_forever()
