# Aether3D

Pocket 3D modeling studio in Rust (wgpu), built for Android + desktop, with a built-in **MCP server** so AI agents can model in the live viewport.

Architecture is inspired by rustudio (editor + engine + MCP server). No rustudio code is included; if you port any, that code is GPL-3.0.

## What it does (v0.4)
- **Modeling:** 5 primitives, gizmo (move/rotate/scale), edit mode (vertex/edge/face, extrude, delete, Catmull-Clark subdivide), modifiers (mirror/array/subdivide).
- **Formats (import + export):** GLB, GLTF, FBX (binary), OBJ, STL, USD (ASCII .usda/.usd). Import also reads node hierarchies (glTF/USD) and diffuse colors.
  **.blend is not supported** (Blender's private binary format). Blender opens all formats above; `tools/to_blend.py` converts to .blend when you have Blender.
- **AI over MCP, no adb:** open the **AI Link** tab, paste your free ngrok authtoken, tap *Create link*, copy the `https://.../mcp/<secret>` link into your AI app as a custom MCP connector.
  The same link carries file transfer: `GET/PUT https://.../files/<secret>/<path>`.
- **AI can build lots of geometry:** `create_objects` (up to 500 objects per undo step), raw `mesh` data, `lathe`, `prism` (any polygon), `torus`, `grid` terrain, plus mesh editing tools.
- **Device check on first launch:** reads RAM, cores, GPU, backend, refresh rate; picks a tier (Low/Medium/High) and tunes render resolution, frame-rate target and a triangle/object budget. Resolution then adapts live. Change it in the **Device** tab.
- **FPS counter** is always on screen (FPS, frame time, render resolution, triangles).

## Verification status
| Part | How it was checked |
|---|---|
| core, MCP, formats, device logic | unit tests; exports read back by **Assimp** (FBX/GLB/GLTF/OBJ/STL), **trimesh** (GLB) and **Pixar USD** (USD) |
| Desktop app (render, UI, FPS, MCP into the live scene, file transfer) | run for real under a virtual display with software Vulkan |
| Android: GPU, touch, clipboard (JNI), device probe via `getprop` | **not run on a phone yet** |
| ngrok tunnel | compiles; **not tested against ngrok** (no internet access to it from the build sandbox) |
| GitHub Actions APK workflow | **passed**: APK build and artifact upload (run `49718301248`) |

Not there yet: loop cut, bevel, inset, materials/textures, glTF textures, FBX animation/skinning, USDC/USDZ, grid.

## MCP without the app (desktop/headless)
    cargo run -p aether3d-mcp -- stdio            # for Claude Desktop-style clients
    AETHER3D_TOKEN=secret cargo run -p aether3d-mcp -- http      # http://127.0.0.1:7878/mcp (Bearer) or /mcp/secret

Tools: get_scene, select_object, create_shape, create_objects, add_object, update_object, duplicate_object, delete_object, clear_scene, undo, redo,
get_mesh, extrude_faces, move_vertices, delete_faces, add_modifier, remove_modifier, apply_modifiers, list_files, export_scene, import_scene, save_scene, load_scene, export_obj.

## Desktop viewport
    cargo run -p aether3d-app        # Rust >= 1.85 and a Vulkan/Metal/GL GPU

On Android, the AI Link tab provides a loopback MCP URL for clients running on the same device. Opening that URL in a browser shows a status page; it is not a web editor. Connecting from another device requires a public tunnel relay (the current ngrok option requires an authtoken).

## Build the APK (easiest: GitHub Actions, nothing to install)
1. Create a GitHub repo and upload this folder (Add file > Upload files).
2. Open the **Actions** tab > **Android APK** > **Run workflow**.
3. After ~20-30 min download `aether3d-apk` from the finished run and install the `.apk` on your phone.

Files you export live in the app's folder: `Android/data/dev.aether3d.app/files/exports/` (Files app), or download them with the link shown after exporting.

## Security defaults
- The local server listens on loopback only and always requires the secret. The public link is only active while you press *Create link*; *Make a new link* revokes the old one instantly.
- Up to 16 simultaneous connections; uploads max 64 MB.
- Requests with a non-local `Origin` header are rejected (DNS-rebinding guard).
- File tools (`export_obj`, `save_scene`, `load_scene`) are confined to the workspace folder: no absolute paths, no `..`.
