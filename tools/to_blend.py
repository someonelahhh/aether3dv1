"""Convert an Aether3D export to a .blend file using Blender in background mode.

    blender -b --python tools/to_blend.py -- scene.glb scene.blend

Aether3D cannot write .blend itself (Blender's private format). Every other export opens in Blender via File > Import.
NOTE: not tested here (no Blender in the build sandbox); operator names follow Blender 4.x.
"""
import os
import sys

import bpy

src, dst = sys.argv[sys.argv.index("--") + 1:][:2]
ext = os.path.splitext(src)[1].lower()
bpy.ops.wm.read_factory_settings(use_empty=True)
if ext in (".glb", ".gltf"):
    bpy.ops.import_scene.gltf(filepath=src)
elif ext == ".fbx":
    bpy.ops.import_scene.fbx(filepath=src)
elif ext == ".obj":
    bpy.ops.wm.obj_import(filepath=src)
elif ext == ".stl":
    bpy.ops.wm.stl_import(filepath=src)
elif ext in (".usd", ".usda", ".usdc"):
    bpy.ops.wm.usd_import(filepath=src)
else:
    raise SystemExit(f"unsupported input {ext}")
bpy.ops.wm.save_as_mainfile(filepath=dst)
print("saved", dst)
