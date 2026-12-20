"""Offline, non-scripted notice reader for both Linux installation routes."""
from html import escape
from urllib.parse import quote


def write_page(folder, edition):
    paths = sorted(p for p in folder.rglob('*') if p.is_file() and not p.is_symlink())
    with (folder / 'index.html').open('x', encoding='utf-8') as out:
        out.write("""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Blent installed notices</title>
<style>body{font:1rem/1.5 system-ui;max-width:70rem;margin:3rem auto;padding:0 1rem}
details{border-top:1px solid #999;padding:.6rem}summary{cursor:pointer}pre{white-space:pre-wrap;overflow-wrap:anywhere}</style>
<h1>Blent installed notices</h1>""")
        out.write(f'<p>{escape(edition)} · <a href="manifest.json">Installation manifest</a></p>')
        for path in paths:
            name = path.relative_to(folder).as_posix()
            if name in ('manifest.json', '.blent-source'):
                continue
            text = escape(path.read_text(encoding='utf-8', errors='replace'))
            out.write(f'<details><summary>{escape(name)}</summary>'
                      f'<a href="{quote(name)}">Original file</a><pre>{text}</pre></details>\n')
        out.write('</html>\n')
