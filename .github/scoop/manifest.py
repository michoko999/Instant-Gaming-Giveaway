"""Écrit le manifeste Scoop d'une version publiée de Giveaway IG.

Utilisé par le workflow « Scoop » :
    python3 manifest.py <tag> <SHA256SUMS.txt> <owner/repo> <fichier à écrire>
"""

import json
import pathlib
import re
import sys

FILE = "GiveawayIG.exe"


def number(version: str) -> tuple[int, ...]:
    if not re.fullmatch(r"\d+(\.\d+)*", version):
        raise SystemExit(f"Version inattendue : {version}")
    return tuple(int(part) for part in version.split("."))


def sha256_of(sums: str) -> str:
    for line in sums.splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[1].lstrip("*") == FILE and re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
            return parts[0].lower()
    raise SystemExit(f"{FILE} absent de SHA256SUMS.txt.")


def manifest(version: str, sha256: str, repo: str) -> str:
    home = f"https://github.com/{repo}"
    base = f"{home}/releases/download"
    content = {
        "version": version,
        "description": "Keeps track of Instant Gaming giveaways and helps you enter them every month (automatic or manual mode).",
        "homepage": home,
        "license": "MIT",
        "architecture": {"64bit": {"url": f"{base}/v{version}/{FILE}", "hash": sha256}},
        "shortcuts": [[FILE, "Giveaway IG"]],
        "persist": "GiveawayIG-data",
        "checkver": {"github": home},
        "autoupdate": {
            "architecture": {"64bit": {"url": f"{base}/v$version/{FILE}"}},
            "hash": {"url": "$baseurl/SHA256SUMS.txt"},
        },
    }
    return json.dumps(content, indent=4, ensure_ascii=False) + "\n"


def main(tag: str, sums: str, repo: str, output: str) -> None:
    version = tag.removeprefix("v")
    path = pathlib.Path(output)
    if path.exists():
        current = json.loads(path.read_text(encoding="utf-8"))["version"]
        # Une ancienne version publiée après coup ne doit pas faire revenir les gens en arrière.
        if number(version) < number(current):
            print(f"Scoop propose déjà {current} : {version} ignorée.")
            return
    sha256 = sha256_of(pathlib.Path(sums).read_text(encoding="utf-8"))
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(manifest(version, sha256, repo), encoding="utf-8")


if __name__ == "__main__":
    main(*sys.argv[1:])
