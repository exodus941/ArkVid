#!/usr/bin/env python3
"""Copy dylibs and programs, with every library they need (outside /System and
/usr/lib), into an app bundle, so it runs on a Mac without Homebrew. Libraries go to
Contents/Frameworks and point at each other with @loader_path; programs go to
Contents/MacOS and point at ../Frameworks.
Usage: bundle-libs.py <App.app> <dylib or program>..."""
import os
import shutil
import subprocess
import sys


def deps(path):
    out = subprocess.run(["otool", "-L", path], capture_output=True, text=True, check=True).stdout
    found = []
    for line in out.splitlines()[1:]:
        p = line.strip().split(" (")[0]
        if p.startswith("/System/") or p.startswith("/usr/lib/"):
            continue
        found.append(p)
    return found


def resolve(ref, origin):
    """A dependency's real file: absolute, or @rpath / @loader_path beside its user."""
    if ref.startswith("@loader_path/") or ref.startswith("@rpath/"):
        name = ref.split("/", 1)[1]
        for d in [os.path.dirname(origin), "/opt/homebrew/lib", "/usr/local/lib"]:
            c = os.path.join(d, name)
            if os.path.exists(c):
                return os.path.realpath(c)
        sys.exit(f"cannot find {ref} (needed by {origin})")
    return os.path.realpath(ref)


def main():
    app, roots = sys.argv[1], sys.argv[2:]
    dest = os.path.join(app, "Contents", "Frameworks")
    bindir = os.path.join(app, "Contents", "MacOS")
    os.makedirs(dest, exist_ok=True)
    todo = []
    for r in roots:
        if r.endswith(".dylib"):
            todo.append((os.path.realpath(r), os.path.basename(r)))
            continue
        out = os.path.join(bindir, os.path.basename(r))
        shutil.copyfile(os.path.realpath(r), out)
        os.chmod(out, 0o755)
        for ref in deps(r):
            subprocess.run(["install_name_tool", "-change", ref, f"@executable_path/../Frameworks/{os.path.basename(ref)}", out], check=True, capture_output=True)
            todo.append((resolve(ref, os.path.realpath(r)), os.path.basename(ref)))
        subprocess.run(["codesign", "--force", "--sign", "-", out], check=True, capture_output=True)
    done = {}
    while todo:
        src, name = todo.pop()
        if name in done:
            continue
        out = os.path.join(dest, name)
        shutil.copyfile(src, out)
        os.chmod(out, 0o755)
        done[name] = src
        subprocess.run(["install_name_tool", "-id", f"@loader_path/{name}", out], check=True, capture_output=True)
        for ref in deps(src):
            if ref.endswith(name) and os.path.basename(ref) == name:
                continue  # its own id
            real = resolve(ref, src)
            dep_name = os.path.basename(ref)
            subprocess.run(["install_name_tool", "-change", ref, f"@loader_path/{dep_name}", out], check=True, capture_output=True)
            todo.append((real, dep_name))
    for name in done:
        subprocess.run(["codesign", "--force", "--sign", "-", os.path.join(dest, name)], check=True, capture_output=True)
    # nothing may still point outside the folder
    for name in done:
        for ref in deps(os.path.join(dest, name)):
            if not ref.startswith("@loader_path/"):
                sys.exit(f"{name} still needs {ref}")
    print(f"{len(done)} libraries in {dest}")


main()
