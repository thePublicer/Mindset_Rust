#!/usr/bin/env python3
"""Build dist/mindset.html: the whole emulator in one web page, without any other file.

  rustup target add wasm32-unknown-unknown      once
  web/build.py [-o emulator.html]
"""
import argparse
import base64
import os
import re
import subprocess

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "wasm32-unknown-unknown"

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument("-o", "--output", default=os.path.join(ROOT, "dist", "mindset.html"))
a = p.parse_args()

# Paths of this computer stay out of the page, so everybody builds the same one.
flags = f"-C strip=symbols --remap-path-prefix={ROOT}=/mindset --remap-path-prefix={os.path.expanduser('~')}=/home"
subprocess.run(["cargo", "build", "--release", "-p", "mindset-web", "--lib", "--target", TARGET], check=True, cwd=ROOT,
               env=dict(os.environ, RUSTFLAGS=flags))
with open(os.path.join(ROOT, "target", TARGET, "release", "mindset_web.wasm"), "rb") as f:
    wasm = f.read()
with open(os.path.join(ROOT, "web", "index.html"), encoding="utf-8") as f:
    page = f.read()
with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
    version = re.search(r'^version = "(.*)"', f.read(), re.M)[1]
page = page.replace("@WASM@", base64.b64encode(wasm).decode()).replace("@VERSION@", version)
os.makedirs(os.path.dirname(os.path.abspath(a.output)), exist_ok=True)
with open(a.output, "w", encoding="utf-8", newline="\n") as f:
    f.write(page)
print(f"wrote {a.output}: {len(page)} bytes, {len(wasm)} of them WebAssembly before encoding")
