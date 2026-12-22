"""Bundle AutoEQ's recommended ParametricEQ files from a local checkout."""

import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote


def generate(source: Path) -> str:
    revision = subprocess.check_output(['git', '-C', source, 'rev-parse', 'HEAD'], text=True).strip()
    results = source / 'results'
    index = (results / 'README.md').read_text(encoding='utf-8')
    profiles = {}
    for name, link in re.findall(r'^- \[(.+)\]\(\./(.+)\)$', index, re.MULTILINE):
        folder = results / unquote(link)
        path, = folder.glob('* ParametricEQ.txt')
        text = path.read_text(encoding='utf-8').strip()
        if name in profiles or not text.startswith('Preamp:') or '\n\n' in text:
            raise ValueError(f'Invalid or duplicate profile: {name}')
        profiles[name] = text
    if f'This list has {len(profiles)} headphone models' not in index or not profiles:
        raise ValueError('Incomplete recommended index')
    notice = (source / 'LICENSE').read_text(encoding='utf-8').strip()
    header = f'https://github.com/jaakkopasanen/AutoEq/tree/{revision}/results\n{notice}'
    return header + '\n\n---\n\n' + '\n\n'.join(f'{name}\n{text}' for name, text in profiles.items()) + '\n'


if __name__ == '__main__':
    output = Path(__file__).resolve().parents[1] / 'crates/navia-core/src/audio/autoeq.txt'
    output.write_bytes(generate(Path(sys.argv[1])).encode('utf-8'))
