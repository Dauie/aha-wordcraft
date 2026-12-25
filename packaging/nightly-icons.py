#!/usr/bin/env python3
"""Verify both approved channels without rewriting the artwork."""
from pathlib import Path
import runpy
import sys

if sys.argv[1:] != ['--check']:
    raise SystemExit('Only --check is supported for Aha Studio channel artwork.')
runpy.run_path(str(Path(__file__).with_name('aha_icons.py')), run_name='__main__')
