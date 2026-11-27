"""Generate a Windows build-input SBOM and license inventory from locked Cargo metadata."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

dist = Path(sys.argv[1])
metadata = json.loads(subprocess.check_output([
    "cargo", "metadata", "--locked", "--format-version", "1",
    "--filter-platform", "x86_64-pc-windows-msvc",
]))
root = metadata["resolve"]["root"]
application = next(p for p in metadata["packages"] if p["id"] == root)
components = {}
notices = [
    "# Third-party inventory",
    "",
    "Cargo's Windows x64 dependency graph includes runtime, build and test inputs.",
    "License expressions below come from package metadata and need redistribution review.",
    "The YOLOX license text accompanies this inventory.",
    "",
]
for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    if package["id"] == root:
        continue
    name, version = package["name"], package["version"]
    reference = package["id"]
    component = {"type": "library", "name": name, "version": version, "bom-ref": reference}
    if package["source"] == "registry+https://github.com/rust-lang/crates.io-index":
        component["purl"] = f"pkg:cargo/{name}@{version}"
    if package["license"]:
        component["licenses"] = [{"expression": package["license"]}]
    components[reference] = component
    source = package["repository"] or package["homepage"] or package["source"] or ""
    notices.append(f"- {name} {version} — {package['license'] or 'review required'} {source}")

model = Path("assets/yolox_tiny.onnx")
model_id = "yolox-tiny-0.1.1rc0"
components[model_id] = {
    "type": "machine-learning-model",
    "name": "YOLOX-Tiny ONNX",
    "version": "0.1.1rc0",
    "bom-ref": model_id,
    "hashes": [{"alg": "SHA-256", "content": hashlib.sha256(model.read_bytes()).hexdigest()}],
    "licenses": [{"license": {"id": "Apache-2.0"}}],
}
notices.append("- YOLOX-Tiny ONNX 0.1.1rc0 — Apache-2.0. See YOLOX-LICENSE.txt.")
dependencies = [
    {"ref": node["id"], "dependsOn": node["dependencies"] + ([model_id] if node["id"] == root else [])}
    for node in metadata["resolve"]["nodes"]
]
dependencies.append({"ref": model_id, "dependsOn": []})
bom = {
    "$schema": "https://cyclonedx.org/schema/bom-1.6.schema.json",
    "bomFormat": "CycloneDX",
    "specVersion": "1.6",
    "version": 1,
    "metadata": {"component": {
        "type": "application", "name": "ImageTwin", "version": application["version"], "bom-ref": root,
    }},
    "components": list(components.values()),
    "dependencies": dependencies,
}
(dist / "ImageTwin.cdx.json").write_text(json.dumps(bom, indent=2) + "\n", encoding="utf-8")
(dist / "THIRD-PARTY-NOTICES.md").write_text("\n".join(notices) + "\n", encoding="utf-8")
