"""Compatibility entry point: generates the Abyss logo, icon and social preview.
Same as `python scripts/generate-brand.py` (needs numpy and Pillow).
"""
from pathlib import Path
import runpy

runpy.run_path(str(Path(__file__).resolve().parent.parent / "scripts" / "generate-brand.py"), run_name="__main__")
