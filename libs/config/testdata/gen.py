# Builds toml-test.json from a toml-test checkout (https://github.com/toml-lang/toml-test,
# tag v1.5.0, MIT licence: see LICENSE-toml-test): every case its tests/files-toml-1.0.0 lists.
#   python3 gen.py path/to/toml-test-1.5.0 > toml-test.json
# valid: {"name", "toml", "json"} (json: toml-test's tagged form, {"type", "value"} leaves);
# invalid: {"name", "toml_b64"} (standard base64, since some are not UTF-8).
import base64, json, os, sys

root = os.path.join(sys.argv[1], "tests")
names = [l.strip() for l in open(os.path.join(root, "files-toml-1.0.0")) if l.strip().endswith(".toml")]
out = {"valid": [], "invalid": []}
for n in names:
    raw = open(os.path.join(root, n), "rb").read()
    if n.startswith("valid/"):
        tagged = json.load(open(os.path.join(root, n[:-5] + ".json"), encoding="utf-8"))
        out["valid"].append({"name": n[:-5], "toml": raw.decode("utf-8"), "json": tagged})
    else:
        out["invalid"].append({"name": n[:-5], "toml_b64": base64.b64encode(raw).decode()})
json.dump(out, sys.stdout, ensure_ascii=False, indent=0, sort_keys=True)
sys.stdout.write("\n")
