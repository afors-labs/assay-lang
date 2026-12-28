#!/usr/bin/env python3
"""Builds assay-<version>.vsix without vsce (which needs Node 20+).

A .vsix is a zip: [Content_Types].xml, extension.vsixmanifest, and the extension under
extension/. Run after `cargo build --release -p assay-lsp` and `npm install`.
"""
import json, os, shutil, stat, sys, zipfile
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
pkg = json.load(open(os.path.join(HERE, "package.json")))
exe = "assay-lsp.exe" if sys.platform == "win32" else "assay-lsp"

# Bundle the release server.
src = os.path.join(ROOT, "target", "release", exe)
if not os.path.exists(src):
    sys.exit("build the server first: cargo build --release -p assay-lsp")
os.makedirs(os.path.join(HERE, "server"), exist_ok=True)
shutil.copy2(src, os.path.join(HERE, "server", exe))

include = ["package.json", "extension.js", "graph.js", "language-configuration.json", "README.md", "syntaxes", "webview", "server", "node_modules"]
files = []
for name in include:
    p = os.path.join(HERE, name)
    if os.path.isdir(p):
        for dp, _, fns in os.walk(p):
            for fn in fns:
                files.append(os.path.relpath(os.path.join(dp, fn), HERE))
    elif os.path.exists(p):
        files.append(name)

exts = sorted({os.path.splitext(f)[1] for f in files if os.path.splitext(f)[1]})
types = "".join(f'<Default Extension="{e}" ContentType="application/octet-stream"/>' for e in exts if e not in (".json", ".js", ".css", ".md"))
overrides = "".join(
    f'<Override PartName="/extension/{f}" ContentType="application/octet-stream"/>' for f in files if not os.path.splitext(f)[1]
)
content_types = (
    '<?xml version="1.0" encoding="utf-8"?>'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension=".vsixmanifest" ContentType="text/xml"/>'
    '<Default Extension=".json" ContentType="application/json"/>'
    '<Default Extension=".js" ContentType="application/javascript"/>'
    '<Default Extension=".css" ContentType="text/css"/>'
    '<Default Extension=".md" ContentType="text/markdown"/>'
    f"{types}{overrides}</Types>"
)
manifest = f"""<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="{pkg['name']}" Version="{pkg['version']}" Publisher="{pkg['publisher']}" />
    <DisplayName>{escape(pkg['displayName'])}</DisplayName>
    <Description xml:space="preserve">{escape(pkg['description'])}</Description>
    <Categories>{escape(','.join(pkg['categories']))}</Categories>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="{escape(pkg['engines']['vscode'])}" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionDependencies" Value="" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionPack" Value="" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace" />
    </Properties>
  </Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true" />
  </Assets>
</PackageManifest>
"""
out = os.path.join(HERE, f"{pkg['name']}-{pkg['version']}.vsix")
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("[Content_Types].xml", content_types)
    z.writestr("extension.vsixmanifest", manifest)
    for f in sorted(files):
        full = os.path.join(HERE, f)
        info = zipfile.ZipInfo.from_file(full, "extension/" + f.replace(os.sep, "/"))
        info.compress_type = zipfile.ZIP_DEFLATED
        # Keep the executable bit on the server.
        info.external_attr = (os.stat(full).st_mode & 0xFFFF) << 16
        with open(full, "rb") as fh:
            z.writestr(info, fh.read())
print(f"wrote {os.path.relpath(out, ROOT)} ({len(files)} files, {os.path.getsize(out) // 1024} KiB)")
