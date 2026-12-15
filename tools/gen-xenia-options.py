#!/usr/bin/env python3
"""Generate src/emulator/xenia_options/data.rs: every Xenia option a Windows build
of Xenia Canary or Xenia Edge accepts on its command line.

Each option comes from a DEFINE_<type>(name, default, description, category)
in the emulator's source. Every config variable is a cxxopts launch option
(cvar.cc ParseLaunchArguments), and Xenia exits on an option it doesn't know,
so an option is listed for a build only when its definition is compiled into
Windows x64 builds and its name and description are in that build's
executable.

    tools/gen-xenia-options.py CANARY_SRC CANARY_EXE EDGE_SRC EDGE_EXE \
        > src/emulator/xenia_options/data.rs

CANARY_SRC / EDGE_SRC are the repositories' src/ folders; the executables
are xenia_canary.exe and xenia_edge.exe from the matching Windows releases.
Standard library only.
"""

import os
import re
import sys

KINDS = {
    "bool": "Bool",
    "int32": "Int",
    "int64": "Int64",
    "uint32": "Uint",
    "uint64": "Uint64",
    "double": "Float",
    "string": "Text",
    "path": "Path",
}

DEFINE = re.compile(
    r"\bDEFINE_(transient_)?(bool|int32|uint32|int64|uint64|double|string|path)(?:_advanced)?\s*\("
)
IDENT = re.compile(r"^[a-z][a-z0-9_]*$")

# What a Windows x64 build defines. Other XE_ macros are 0; anything else
# (compiler, SDK or option macros) is unknown and kept.
WINDOWS = {
    "XE_PLATFORM_WIN32": 1,
    "XE_ARCH_AMD64": 1,
    "XE_COMPILER_MSVC": 1,
    "VK_USE_PLATFORM_WIN32_KHR": 1,
}


def eval_condition(expr):
    """True/False for a #if expression on Windows x64; None when unknown."""
    expr = expr.split("//")[0].strip()
    names = set(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", expr)) - {"defined"}
    env = {}
    for name in names:
        if name in WINDOWS:
            env[name] = WINDOWS[name]
        elif name.startswith(("XE_PLATFORM_", "XE_ARCH_")):
            env[name] = 0
        else:
            return None
    py = re.sub(r"defined\s*\(\s*(\w+)\s*\)", r"\1", expr)
    py = re.sub(r"defined\s+(\w+)", r"\1", py)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"!(?!=)", " not ", py)
    try:
        return bool(eval(py, {"__builtins__": {}}, env))
    except Exception:
        return None


def active_lines(text):
    """Yield (offset, active) per line: False inside a branch Windows x64
    builds skip."""
    stack = []  # (this branch active, some branch taken, parent active)
    offset = 0
    for line in text.splitlines(keepends=True):
        s = line.strip()
        m = re.match(r"#\s*(ifdef|ifndef|if|elif|else|endif)\b(.*)", s)
        parent = all(b[0] is not False for b in stack)
        if m:
            kind, rest = m.group(1), m.group(2).strip()
            if kind in ("ifdef", "ifndef"):
                v = eval_condition(f"defined({rest})")
                if kind == "ifndef" and v is not None:
                    v = not v
                stack.append([v, v is True, parent])
            elif kind == "if":
                v = eval_condition(rest)
                stack.append([v, v is True, parent])
            elif kind == "elif" and stack:
                top = stack[-1]
                v = False if top[1] else eval_condition(rest)
                top[0] = v
                top[1] = top[1] or v is True
            elif kind == "else" and stack:
                top = stack[-1]
                top[0] = False if top[1] else (None if top[0] is None else True)
            elif kind == "endif" and stack:
                stack.pop()
        yield offset, all(b[0] is not False for b in stack)
        offset += len(line)


def split_args(text, start):
    """The comma-separated arguments of a call whose '(' ends at start."""
    depth, i, cur, args, quoted = 1, start, "", [], False
    while i < len(text) and depth:
        c = text[i]
        if quoted:
            cur += c
            if c == "\\":
                cur += text[i + 1]
                i += 1
            elif c == '"':
                quoted = False
        elif c == '"':
            quoted = True
            cur += c
        elif c in "([{":
            depth += 1
            cur += c
        elif c in ")]}":
            depth -= 1
            if depth:
                cur += c
        elif c == "," and depth == 1:
            args.append(cur.strip())
            cur = ""
        else:
            cur += c
        i += 1
    args.append(cur.strip())
    return args


def unescape(s):
    return (
        s.replace('\\"', '"').replace("\\n", "\n").replace("\\t", " ").replace("\\\\", "\\")
    )


def literal(arg):
    parts = re.findall(r'"((?:[^"\\]|\\.)*)"', arg)
    return unescape("".join(parts)) if parts else None


def default_value(kind, arg):
    """The default as Xenia's launch syntax spells it, or None when the
    source gives an expression."""
    arg = arg.strip()
    if kind in ("string", "path"):
        if re.fullmatch(r'(?:"(?:[^"\\]|\\.)*"\s*)+', arg):
            return literal(arg)
        return None
    if kind == "bool":
        return arg if arg in ("true", "false") else None
    if kind == "double":
        m = re.fullmatch(r"(-?\d+(?:\.\d*)?(?:e-?\d+)?)f?", arg)
        return m.group(1) if m else None
    m = re.fullmatch(r"(-?(?:0x[0-9A-Fa-f]+|\d+))[uUlL]*", arg)
    return m.group(1) if m else None


def parse(src):
    out = {}
    for root, _, files in os.walk(src):
        for name in files:
            if not name.endswith((".cc", ".cpp", ".h")):
                continue
            path = os.path.join(root, name)
            text = open(path, encoding="utf-8", errors="replace").read()
            starts = list(active_lines(text))
            for m in DEFINE.finditer(text):
                if "#define" in text[text.rfind("\n", 0, m.start()) + 1 : m.start()]:
                    continue
                active = True
                for off, act in starts:
                    if off > m.start():
                        break
                    active = act
                if not active:
                    continue
                args = split_args(text, m.end())
                if len(args) < 4 or not IDENT.match(args[0]):
                    continue
                kind = m.group(2)
                desc = literal(args[2]) or ""
                out[args[0]] = {
                    "kind": KINDS[kind],
                    "default": default_value(kind, args[1]),
                    "help": desc,
                    "section": literal(args[3]) or "",
                    "transient": bool(m.group(1)),
                }
    return out


def in_executable(key, opt, data):
    """The option's name and the start of its description are in the
    executable. Names of up to 8 characters are often compiled into the code
    as immediates rather than stored as strings, so any occurrence counts."""
    desc = opt["help"].split("\n")[0][:40]
    if len(desc) >= 15 and desc.encode() not in data:
        return False
    return key.encode() in data


def choices(kind, text):
    """Values the description lists: "Use: [a, b]" for text options, or
    "0 = label" / "0 - label" pairs for numbers."""
    if kind == "Text":
        m = re.search(r"\[\s*([A-Za-z0-9_\-]+(?:\s*,\s*[A-Za-z0-9_\-]+)+)\s*\]", text)
        if m:
            return [(v.strip(), v.strip()) for v in m.group(1).split(",")]
        return []
    if kind not in ("Int", "Int64", "Uint", "Uint64"):
        return []
    pairs = re.findall(
        r"(?:^|[\s(,:])(-?\d+)\s*(?:=|-)\s*([A-Za-z0-9][^,\n;()]*?)(?=\s*(?:[,;\n)]|\(|$|\.(?:\s|$)))",
        text,
    )
    seen, out = set(), []
    for value, label in pairs:
        if value in seen:
            continue
        seen.add(value)
        label = label.strip().rstrip(".")
        if not re.search(r"[A-Za-z]", label):
            continue
        if len(label) > 30:
            label = label[:29].rstrip() + "…"
        out.append((value, label))
    return out if len(out) >= 2 else []


def one_line(text):
    return " ".join(line.strip() for line in text.splitlines() if line.strip())


def rust(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def main():
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    builds = {}
    for label, src, exe in (("canary", sys.argv[1], sys.argv[2]), ("edge", sys.argv[3], sys.argv[4])):
        data = open(exe, "rb").read()
        opts = parse(src)
        builds[label] = {k: v for k, v in opts.items() if in_executable(k, v, data)}
        print(f"{label}: {len(opts)} defined, {len(builds[label])} in the Windows build", file=sys.stderr)

    keys = sorted(set(builds["canary"]) | set(builds["edge"]))
    lines = [
        "// @generated by tools/gen-xenia-options.py: do not edit by hand.",
        "//",
        "// Every option the Windows builds of Xenia Canary and Xenia Edge accept,",
        "// from the DEFINE_* config variables in their source, kept when the",
        "// option is compiled into the release executable.",
        "",
        "use super::{BuildOption, Kind, XeniaOption};",
        "",
        "pub static OPTIONS: &[XeniaOption] = &[",
    ]
    for key in keys:
        c, e = builds["canary"].get(key), builds["edge"].get(key)
        main_opt = c or e
        text = main_opt["help"]

        def build(o):
            if not o:
                return "None"
            d = "None" if o["default"] is None else f"Some({rust(o['default'])})"
            ch = ", ".join(f"({rust(v)}, {rust(l)})" for v, l in choices(o["kind"], o["help"]))
            return (
                f"Some(BuildOption {{ kind: Kind::{o['kind']}, default: {d}, "
                f"transient: {str(o['transient']).lower()}, choices: &[{ch}] }})"
            )

        lines.append("    XeniaOption {")
        lines.append(f"        key: {rust(key)},")
        lines.append(f"        section: {rust(main_opt['section'])},")
        lines.append(f"        help: {rust(one_line(text))},")
        lines.append(f"        canary: {build(c)},")
        lines.append(f"        edge: {build(e)},")
        lines.append("    },")
    lines.append("];")
    sys.stdout.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
