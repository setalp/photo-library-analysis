#!/usr/bin/env python3
"""Fetch or verify the pinned OpenCV Zoo face models and their licenses."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile

REV = "48b10fa505aeb51fbd127fc60a5c660040e823b7"
DEST = Path(__file__).resolve().parents[2] / ".local" / "models" / "faces"
MODELS = [
    ("yunet", "face_detection_yunet", "face_detection_yunet_2023mar", "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4"),
    ("sface", "face_recognition_sface", "face_recognition_sface_2021dec", "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79"),
]


def fetch(url, path, checksum=None):
    if path.is_file() and (not checksum or hashlib.sha256(path.read_bytes()).hexdigest() == checksum):
        return
    with tempfile.TemporaryDirectory(dir=DEST) as tmp:
        downloaded = Path(tmp) / path.name
        subprocess.run(["curl", "-fsSL", "--retry", "3", url, "-o", str(downloaded)], check=True)
        if checksum and hashlib.sha256(downloaded.read_bytes()).hexdigest() != checksum:
            raise ValueError(f"Invalid digest for {path.name}")
        downloaded.replace(path)


def verify(directory=DEST):
    for name, _, _, checksum in MODELS:
        path = directory / (name + '.onnx')
        if hashlib.sha256(path.read_bytes()).hexdigest() != checksum:
            raise ValueError(f'Unexpected model checksum: {name}')
        if not (directory / (name + '-LICENSE')).read_text().strip():
            raise ValueError(f'Missing model license: {name}')


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true',
                        help='verify existing files without downloading or changing them')
    args = parser.parse_args(argv)
    if not args.check:
        DEST.mkdir(parents=True, exist_ok=True)
        for name, folder, model, sha in MODELS:
            fetch(f"https://media.githubusercontent.com/media/opencv/opencv_zoo/{REV}/models/{folder}/{model}.onnx", DEST / (name + ".onnx"), sha)
            fetch(f"https://raw.githubusercontent.com/opencv/opencv_zoo/{REV}/models/{folder}/LICENSE", DEST / (name + "-LICENSE"))
    try:
        verify(DEST)
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
    print(f"Verified YuNet and SFace at {DEST}")


if __name__ == "__main__":
    main()
