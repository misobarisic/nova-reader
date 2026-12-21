"""Release gates run on the checked-out tagged commit, never a prior main build."""
import os
import re
import subprocess
import tomllib
from pathlib import Path


def validate(tag, version):
    if tag != f'v{version}':
        raise RuntimeError(f'Tag {tag!r} must equal v{version}')
    # Betas are `-beta.N` of the version they lead to, and get its version code.
    match = re.fullmatch(r'([0-9]+)\.([0-9]+)\.([0-9]+)(-beta\.[1-9][0-9]*)?', version)
    if not match or any(int(part) > 255 for part in match.groups()[:3]):
        raise RuntimeError('Releases require major.minor.patch components <=255, with an optional -beta.N')


def main():
    if os.environ.get('GITHUB_REF_TYPE') != 'tag':
        return
    version = tomllib.loads(Path('Cargo.toml').read_text())['package']['version']
    tag = os.environ['GITHUB_REF_NAME']
    validate(tag, version)
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    tagged = subprocess.check_output(['git', 'rev-parse', f'refs/tags/{tag}^{{commit}}'], text=True).strip()
    if head != tagged or head != os.environ['GITHUB_SHA']:
        raise RuntimeError('Checkout must be the exact tagged commit')


if __name__ == '__main__':
    main()
