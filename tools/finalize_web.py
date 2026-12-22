#!/usr/bin/env python3
"""Version generated scripts, preload wasm, and keep precompressed assets current."""
import gzip
import hashlib
from pathlib import Path
import re
import sys


def _wasm_urls(script_text: str) -> list[str]:
    return list(dict.fromkeys(re.findall(r'["\'](/?(?:\./)?assets/[^"\'?]+\.wasm)["\']', script_text)))


def _ensure_gzip(path: Path) -> None:
    gz = path.with_name(path.name + '.gz')
    if not gz.is_file() or gz.stat().st_mtime < path.stat().st_mtime:
        gz.write_bytes(gzip.compress(path.read_bytes(), compresslevel=9, mtime=0))


def finalize(directory: Path) -> None:
    index = directory / 'index.html'
    content = index.read_text()
    wasm_preloads: list[str] = []

    def version(match: re.Match) -> str:
        url = match.group(2).split('?', 1)[0]
        script = directory / url.lstrip('/')
        if not script.is_file():
            raise ValueError(f'Generated script not found: {url}')
        raw = script.read_bytes()
        digest = hashlib.sha256(raw).hexdigest()[:20]
        _ensure_gzip(script)
        for wasm_url in _wasm_urls(raw.decode('utf-8', errors='ignore')):
            wasm_file = directory / wasm_url.lstrip('/')
            if wasm_file.is_file():
                _ensure_gzip(wasm_file)
                if wasm_url not in wasm_preloads:
                    wasm_preloads.append(wasm_url)
        return f'{match.group(1)}{url}?v={digest}{match.group(3)}'

    content, count = re.subn(r'((?:src|href)=")(/?(?:\./)?assets/[^"?]+\.js(?:\?[^"]*)?)(")', version, content)
    if count == 0:
        raise ValueError('No generated scripts found in index.html')

    # Preload the hashed wasm binary alongside the JS loader to avoid a serial round-trip.
    if wasm_preloads and '</head>' in content:
        tags = []
        for wasm_url in wasm_preloads:
            tag = f'<link rel="preload" as="fetch" href="{wasm_url}" crossorigin>'
            if tag not in content and f'href="{wasm_url}"' not in content:
                tags.append(tag)
        if tags:
            content = content.replace('</head>', ''.join(tags) + '</head>', 1)

    index.write_text(content)
    # Remove any pre-compressed copies of index.html made before finalize rewrote it.
    for ext in ('.gz', '.br'):
        stale = index.with_name(index.name + ext)
        if stale.is_file():
            stale.unlink()


if __name__ == '__main__':
    finalize(Path(sys.argv[1]))
