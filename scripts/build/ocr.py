#!/usr/bin/env python3
"""Build pinned OCR libraries and models as a verified, atomically selected generation."""
import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from artifacts import hashes, read_manifest, sha, toolchain_identity, write_manifest

ROOT = Path(__file__).resolve().parents[2]
ARTIFACTS = {
    'tesseract-5.5.1.tar.gz': ('https://codeload.github.com/tesseract-ocr/tesseract/tar.gz/refs/tags/5.5.1', 'a7a3f2a7420cb6a6a94d80c24163e183cf1d2f1bed2df3bbc397c81808a57237'),
    'leptonica-1.85.0.tar.gz': ('https://codeload.github.com/DanBloomberg/leptonica/tar.gz/refs/tags/1.85.0', 'c01376bce0379d4ea4bc2ec5d5cbddaa49e2f06f88242619ab8c059e21adf233'),
    'eng.traineddata': ('https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/eng.traineddata', '7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2'),
    'hin.traineddata': ('https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/hin.traineddata', '4c73ffc59d497c186b19d1e90f5d721d678ea6b2e277b719bee4e2af12271825'),
    'tessdata-LICENSE': ('https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/LICENSE', 'cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30'),
}
COMMON_FLAGS = ('-DCMAKE_BUILD_TYPE=Release', '-DCMAKE_INSTALL_LIBDIR=lib',
                '-DCMAKE_OSX_ARCHITECTURES=arm64', '-DCMAKE_OSX_DEPLOYMENT_TARGET=15.0', '-DBUILD_SHARED_LIBS=OFF')
LEPTONICA_FLAGS = ('-DENABLE_ZLIB=OFF', '-DENABLE_PNG=OFF', '-DENABLE_GIF=OFF', '-DENABLE_JPEG=OFF',
                   '-DENABLE_TIFF=OFF', '-DENABLE_WEBP=OFF', '-DENABLE_OPENJPEG=OFF')
TESSERACT_FLAGS = ('-DGRAPHICS_DISABLED=ON', '-DDISABLED_LEGACY_ENGINE=ON', '-DOPENMP_BUILD=OFF',
                   '-DBUILD_TRAINING_TOOLS=OFF', '-DDISABLE_TIFF=ON', '-DDISABLE_ARCHIVE=ON', '-DDISABLE_CURL=ON')


def fetch(downloads):
    downloads.mkdir(parents=True, exist_ok=True)
    for name, (url, expected) in ARTIFACTS.items():
        path = downloads / name
        if path.is_file() and sha(path) == expected:
            continue
        with tempfile.TemporaryDirectory(prefix='fetch-', dir=downloads) as directory:
            temporary = Path(directory) / name
            subprocess.run(['curl', '--fail', '--location', '--silent', '--show-error', '--max-time', '90',
                            url, '-o', str(temporary)], check=True)
            if sha(temporary) != expected:
                raise ValueError('OCR download digest mismatch: ' + name)
            temporary.replace(path)


def build_inputs(root):
    names = ['scripts/build/ocr.py', 'scripts/build/artifacts.py']
    names += ['.local/ocr-backend/downloads/' + name for name in ARTIFACTS]
    return {'files': hashes(root, names),
            'flags': {'common': list(COMMON_FLAGS), 'leptonica': list(LEPTONICA_FLAGS), 'tesseract': list(TESSERACT_FLAGS)},
            'environment': {name: os.environ.get(name, '') for name in
                            ('CC', 'CXX', 'CFLAGS', 'CXXFLAGS', 'LDFLAGS', 'SDKROOT', 'DEVELOPER_DIR')}}


def output_hashes(generation):
    required = ('prefix/lib/libleptonica.a', 'prefix/lib/libtesseract.a',
                'prefix/include/leptonica/allheaders.h', 'prefix/include/tesseract/baseapi.h',
                'OCRModels/eng.traineddata', 'OCRModels/hin.traineddata', 'OCRModels/tessdata-LICENSE',
                'OCRModels/tesseract-LICENSE', 'OCRModels/leptonica-LICENSE')
    for name in required:
        path = generation / name
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError('Missing or empty OCR build product: ' + str(path))
    return hashes(generation, ('prefix', 'OCRModels'))


def cache_matches(generation, inputs, toolchain):
    try:
        manifest = read_manifest(generation / 'ocr-build.json')
        return (manifest.get('version') == 'atlas-ocr-build-1' and manifest.get('inputs') == inputs
                and manifest.get('toolchain') == toolchain and manifest.get('products') == output_hashes(generation))
    except (OSError, ValueError):
        return False


def compile_generation(generation, downloads):
    sources = generation / 'sources'
    sources.mkdir()
    prefix = generation / 'prefix'
    for name in ('leptonica-1.85.0', 'tesseract-5.5.1'):
        subprocess.run(['tar', '-xf', str(downloads / (name + '.tar.gz')), '-C', str(sources)], check=True)
        build_directory = generation / (name + '-build')
        flags = LEPTONICA_FLAGS if name.startswith('leptonica') else (*TESSERACT_FLAGS, '-DCMAKE_PREFIX_PATH=' + str(prefix))
        subprocess.run(['cmake', '-S', str(sources / name), '-B', str(build_directory),
                        '-DCMAKE_INSTALL_PREFIX=' + str(prefix), *COMMON_FLAGS, *flags], check=True)
        subprocess.run(['cmake', '--build', str(build_directory), '--parallel', '2'], check=True)
        subprocess.run(['cmake', '--install', str(build_directory)], check=True)
    models = generation / 'OCRModels'
    models.mkdir()
    for name in ('eng.traineddata', 'hin.traineddata', 'tessdata-LICENSE'):
        shutil.copy2(downloads / name, models / name)
        if sha(models / name) != ARTIFACTS[name][1]:
            raise ValueError('Copied OCR model differs from the pin: ' + name)
    shutil.copy2(sources / 'tesseract-5.5.1/LICENSE', models / 'tesseract-LICENSE')
    shutil.copy2(sources / 'leptonica-1.85.0/leptonica-license.txt', models / 'leptonica-LICENSE')


def build(root=ROOT):
    backend = root / '.local/ocr-backend'
    generations = backend / 'generations'
    generations.mkdir(parents=True, exist_ok=True)
    # Concurrent bootstrap/native invocations must not replace inputs mid-build.
    with (backend / 'build.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        downloads = backend / 'downloads'
        fetch(downloads)
        inputs = build_inputs(root)
        toolchain = toolchain_identity()
        toolchain['cmake'] = subprocess.check_output(['cmake', '--version'], text=True).strip()
        current = backend / 'current'
        if not cache_matches(current, inputs, toolchain):
            generation = Path(tempfile.mkdtemp(prefix='build-', dir=generations))
            link = backend / ('current-' + generation.name)
            try:
                compile_generation(generation, downloads)
                if inputs != build_inputs(root):
                    raise ValueError('OCR inputs changed while compiling; rebuild')
                write_manifest(generation / 'ocr-build.json', {'version': 'atlas-ocr-build-1', 'inputs': inputs,
                               'toolchain': toolchain, 'products': output_hashes(generation)})
                # The compiled prefix keeps its original path. One link selects
                # libraries, headers, models, and their manifest together.
                link.symlink_to(generation.relative_to(backend), target_is_directory=True)
                link.replace(current)
            except BaseException:
                if link.is_symlink():
                    link.unlink()
                if current.resolve() != generation:
                    shutil.rmtree(generation)
                raise
        print('Pinned OCR libraries, headers, models, and licenses verified.')
    return current


if __name__ == '__main__':
    try:
        build()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
