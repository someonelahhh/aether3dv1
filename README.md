# Aether3D

Pocket 3D modeling studio in Rust (wgpu), built for Android + desktop, with a built-in **MCP server** so AI agents can model in the live viewport.

Architecture is inspired by rustudio (editor + engine + MCP server). No rustudio code is included; if you port any, that code is GPL-3.0.

## What it does (v0.4)
- **Modeling:** 5 primitives, gizmo (move/rotate/scale), edit mode (vertex/edge/face, extrude, delete, Catmull-Clark subdivide), modifiers (mirror/array/subdivide).
- **Formats (import + export):** GLB, GLTF, FBX (binary), OBJ, STL, USD (ASCII .usda/.usd). Import also reads node hierarchies (glTF/USD) and diffuse colors.
  **.blend is not supported** (Blender's private binary format). Blender opens all formats above; `tools/to_blend.py` converts to .blend when you have Blender.
- **Landscape editor:** the Android app opens in landscape. A clear project start screen offers new, saved, and imported projects; use **Save project** to keep a scene on the device.
- **Obsidian Studio interface:** a compact, horizontally scrollable floating toolbar keeps editor tools on one row; a collapsible properties drawer and fixed bottom navigation reserve space instead of covering the 3D viewport. Drawer contents scroll independently on small screens.
- **Camera navigation:** on touchscreens, one analog stick strafes and moves forward/back; drag anywhere else in the viewport to look around at the same time. Two-finger drag pans and pinch zooms. On desktop, use WASD and Q/E, right/middle mouse drag to pan, and the wheel to zoom.
- **AI over MCP, no ngrok or Cloudflare setup:** the MCP server runs inside Aether3D and shows a token-protected Wi-Fi URL for MCP clients on the same network. Use **AI Link > Start free public link** to create a temporary HTTPS localhost.run URL over a pinned SSH connection. No account, API key, or separate app is required; the hostname changes when restarted.
  Opening a valid MCP URL in a browser shows a status page; configure the URL in an MCP-capable AI client to call tools. The public domain is temporary and supplied by the relay; a permanent custom domain still needs a separately configured host.
  The matching base URL also carries file transfer: `GET/PUT <base>/files/<secret>/<path>`.
- **AI can build lots of geometry:** `create_objects` (up to 500 objects per undo step), raw `mesh` data, `lathe`, `prism` (any polygon), `torus`, `grid` terrain, plus mesh editing tools.
- **Device check on first launch:** reads RAM, cores, GPU, backend, refresh rate; picks a tier (Low/Medium/High) and tunes render resolution, frame-rate target and a triangle/object budget. Resolution then adapts live. Change it in the **Device** tab.
- **FPS counter** is always on screen (FPS, frame time, render resolution, triangles).

## Verification status
| Part | How it was checked |
|---|---|
| core, MCP, formats, device logic | unit tests; exports read back by **Assimp** (FBX/GLB/GLTF/OBJ/STL), **trimesh** (GLB) and **Pixar USD** (USD) |
| Desktop app (render, UI, FPS, MCP into the live scene, file transfer) | run for real under a virtual display with software Vulkan |
| Android: GPU, touch, clipboard (JNI), device probe via `getprop` | **not run on a phone yet** |
| localhost.run public tunnel | free temporary HTTPS URL over SSH; requires Internet access and the service to remain available |
| GitHub Actions APK workflow | **passed**: APK build and artifact upload (run `49718301248`) |

Not there yet: loop cut, bevel, inset, materials/textures, glTF textures, FBX animation/skinning, USDC/USDZ, grid.

## MCP without the app (desktop/headless)
    cargo run -p aether3d-mcp -- stdio            # for Claude Desktop-style clients
    AETHER3D_TOKEN=secret cargo run -p aether3d-mcp -- http      # http://127.0.0.1:7878/mcp (Bearer) or /mcp/secret

Tools: get_scene, select_object, create_shape, create_objects, add_object, update_object, duplicate_object, delete_object, clear_scene, undo, redo,
get_mesh, extrude_faces, move_vertices, delete_faces, add_modifier, remove_modifier, apply_modifiers, list_files, export_scene, import_scene, save_scene, load_scene, export_obj.

## Viewport and public MCP link
    cargo run -p aether3d-app        # Rust >= 1.85 and a Vulkan/Metal/GL GPU

The public tunnel uses localhost.run's free service, which may change availability or terms. The application pins the SSH host key and does not send the MCP URL token until that key is verified. Public access only lasts while Aether3D and its Internet connection remain active.

## Build the APK (easiest: GitHub Actions, nothing to install)
1. Create a GitHub repo and upload this folder (Add file > Upload files).
2. Open the **Actions** tab > **Android APK** > **Run workflow**.
3. After ~20-30 min download `aether3d-apk` from the finished run and install the `.apk` on your phone.

Files you export live in the app's folder: `Android/data/dev.aether3d.app/files/exports/` (Files app), or download them with the link shown after exporting.

## Security defaults
- The app-hosted server listens on network interfaces and always requires the secret. Share the Wi-Fi URL only with trusted MCP clients; *Make a new link* revokes old URLs instantly. The public link is only active while its tunnel runs.
- Up to 16 simultaneous connections; uploads max 64 MB.
- Requests with a non-local `Origin` header are rejected (DNS-rebinding guard).
- File tools (`export_obj`, `save_scene`, `load_scene`) are confined to the workspace folder: no absolute paths, no `..`.
