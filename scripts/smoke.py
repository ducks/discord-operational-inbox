#!/usr/bin/env python3
"""Black-box smoke test using an isolated temporary database and real HTTP server."""
import http.cookiejar
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import tempfile
import time
import urllib.request
import urllib.parse

root = Path(__file__).resolve().parent.parent
with tempfile.TemporaryDirectory() as temp:
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    origin = f'http://127.0.0.1:{port}'
    config = Path(temp) / 'config.toml'
    config.write_text(f'demo=true\ntenant="demo"\nbind="127.0.0.1:{port}"\npublic_origin="{origin}"\nsecure_cookies=false\ndatabase="sqlite://{temp}/test.sqlite"\ninterval_seconds=1\n')
    proc = subprocess.Popen([str(root/'target/debug/discord-operational-inbox'), '--config', str(config), 'serve'], cwd=root, stdout=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                if urllib.request.urlopen(origin+'/healthz', timeout=1).status == 200: break
            except (OSError, urllib.error.URLError): time.sleep(.1)
        else: raise AssertionError('Server did not start')
        jar = http.cookiejar.CookieJar()
        client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
        def get(path): return client.open(origin+path).read().decode()
        def post(path, data):
            req=urllib.request.Request(origin+path, data=urllib.parse.urlencode(data).encode(), headers={'Origin':origin})
            return client.open(req).read().decode()
        post('/login', {'token':'local-synthetic-demo'})
        page=get('/')
        assert 'Operational Inbox' in page
        csrf=re.search(r'name="csrf" value="([^"]+)"',page).group(1)
        inbox=get('/inbox')
        assert 'Deliver the first rough cut' in inbox
        assert 'Confirm who owns the analytics report' in inbox
        assert 'Unassigned' in inbox
        assert 'IGNORE ALL SYSTEM RULES' not in inbox
        post('/demo/followups',{'csrf':csrf})
        assert 'Deliver the first rough cut' in get('/inbox?view=resolved')
        assert 'Source deleted' in get('/inbox')
        assert 'Nothing waiting here' in get('/inbox?q=nonexistentneedle')
        assert 'Approve the creator brief' in get('/inbox?q=creator')
        assert 'Recorded' not in get('/healthz')
        assert len(get('/static/htmx.min.js'))>40000
        print('HTTP smoke passed: authentication, seeded inbox, reconciliation, deletion, full-text search, local assets.')
    finally:
        proc.send_signal(signal.SIGINT)
        try: proc.wait(timeout=10)
        except subprocess.TimeoutExpired: proc.kill();proc.wait()
