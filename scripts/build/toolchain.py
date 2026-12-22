#!/usr/bin/env python3
"""Fail early when the selected tools cannot build the Apple Silicon app."""
import os
import platform
import re
import shutil
import subprocess
import sys


def swift_version(text):
    match = re.search(r'Swift version (\d+)\.(\d+)', text)
    if not match or tuple(map(int, match.groups())) < (6, 3):
        raise ValueError('Swift 6.3 or newer is required by the pinned MLX package. Select a full Xcode with DEVELOPER_DIR or xcode-select.')


def check():
    if sys.version_info < (3, 9):
        raise ValueError('Python 3.9 or newer is required for build and packaging tools.')
    if platform.system() != 'Darwin' or platform.machine() != 'arm64':
        raise ValueError('Build on an Apple Silicon Mac in a native ARM64 shell; Rosetta and Intel builds are unsupported.')
    required = ('cargo', 'rustc', 'python3', 'cmake', 'xcodebuild', 'swiftc', 'clang++',
                'curl', 'patch', 'xcrun', 'codesign', 'ditto')
    missing = [name for name in required if not shutil.which(name)]
    if missing:
        raise ValueError('Missing build prerequisites: ' + ', '.join(missing) + '. See CONTRIBUTING.md.')
    if os.environ.get('CARGO_BUILD_TARGET'):
        raise ValueError('Unset CARGO_BUILD_TARGET for this native ARM64 build; the packaging scripts use target/release.')
    compiler = subprocess.check_output(['xcrun', '--find', 'swiftc'], text=True).strip()
    if '.app/Contents/Developer/' not in compiler:
        raise ValueError('Select full Xcode, not Command Line Tools. Set DEVELOPER_DIR to Xcode.app/Contents/Developer.')
    xcode = subprocess.check_output(['xcodebuild', '-version'], text=True).strip()
    swift = subprocess.check_output(['swiftc', '--version'], text=True).strip()
    swift_version(swift)
    rust = subprocess.check_output(['rustc', '-vV'], text=True)
    if 'host: aarch64-apple-darwin' not in rust.splitlines():
        raise ValueError('Install the native aarch64-apple-darwin Rust toolchain; the current rustc host is not ARM64 macOS.')
    metal = subprocess.run(['xcrun', 'metal', '-v'], text=True, capture_output=True)
    if metal.returncode:
        raise ValueError('The selected Xcode Metal Toolchain is unavailable. Install it in Xcode Settings > Components, or run xcodebuild -downloadComponent MetalToolchain.\n' + metal.stderr.strip())
    print(xcode + '\n' + swift + '\nNative ARM64 Rust and Metal compiler verified; deployment target: macOS 15.0.')


if __name__ == '__main__':
    try:
        check()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
