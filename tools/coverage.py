#!/usr/bin/env python3
"""Which effect keys of a game-data version does the Rust engine never mention?

    python3 tools/coverage.py DATA_DIR [--prev OLD_DATA_DIR] [--all]

DATA_DIR is <Stronghold-Protocol>/data/versions/<slug>. The engine mostly dispatches effects on the key strings of
the data (buff.key, effectKey, unlockType ...). A key that is no string literal anywhere under crates/act3/src is
  [CHECK]   when the upstream JS (<Stronghold-Protocol>/server and shared, --upstream) names it: either the port is
            owed and the effect silently does nothing, or the engine reaches it another way (some equipment is
            dispatched on the item id, effects.rs) - read the code to tell which;
  [LABEL]   when upstream does not name it either: a data label nothing dispatches on (shown with --all).
Fields whose common value is the unnamed default branch (effectType, countMode, thresholdTemplate) are not scanned.
Exit status 1 when a [CHECK] key exists.

--prev also lists what changed since an older version: new keys, and known keys whose parameter names changed.
--all prints the handled keys too.

Limit: a literal only proves the key is mentioned, not that every hook of the upstream handler is ported.
"""
import argparse, collections, glob, json, os, re, sys

# (label, file, path): path walks dict keys; "*" = every value of a dict, "[]" = every element of a list
FIELDS = [
    ("指挥官 buff", "bands", "*.buffs.[].key"),
    ("指挥官技能 buff", "bands", "*.skills.[].buffs.[].key"),
    ("指挥官技能 解锁条件", "bands", "*.skills.[].unlockType"),
    ("指挥官技能 次数限制", "bands", "*.skills.[].availType"),
    ("指挥官技能 类型", "bands", "*.skills.[].type"),
    ("指挥官技能 目标", "bands", "*.skills.[].targetType"),
    ("指挥官技能 目标过滤", "bands", "*.skills.[].targetFilterType"),
    ("效果 buff", "effects", "*.buffs.[].key"),
    ("效果 计数", "effects", "*.counterType"),
    ("装备 buff", "items", "*.buffs.[].key"),
    ("装备 kind", "items", "*.kind"),
    ("盟约 buff", "bonds", "*.buffs.[].key"),
    ("盟约 层数里程碑", "bonds", "*.layerMilestones.[].effect"),
    ("驻场 effectKey", "garrisons", "*.effectKey"),
    ("驻场 触发时机", "garrisons", "*.eventType"),
    ("驻场 战斗符文", "garrisons", "*.battleRuneKey"),
    ("悬赏 buff", "choices", "bounty.[].adds.[].buffKey"),
]


def walk(node, parts, owner, top):
    """yield (value, owner record, top-level id) for every node the path reaches"""
    if not parts:
        yield node, owner, top
        return
    head, rest = parts[0], parts[1:]
    if head == "*":
        if isinstance(node, dict):
            for k, v in node.items():
                yield from walk(v, rest, v, top or k)
    elif head == "[]":
        if isinstance(node, list):
            for v in node:
                yield from walk(v, rest, v, top)
    elif isinstance(node, dict) and head in node:
        yield from walk(node[head], rest, owner, top)


def collect(data_dir):
    """label -> key -> {"users": [names], "params": set of bb / bbStr parameter names}"""
    out, names = collections.OrderedDict(), {}
    for label, fname, path in FIELDS:
        p = os.path.join(data_dir, fname + ".json")
        if not os.path.exists(p):
            continue
        if fname not in names:
            names[fname] = json.load(open(p, encoding="utf-8"))
        root = names[fname]
        keys = out.setdefault(label, collections.OrderedDict())
        for value, owner, top in walk(root, path.split("."), None, None):
            if not isinstance(value, str) or not value:
                continue
            e = keys.setdefault(value, {"users": [], "params": set()})
            rec = root.get(top) if isinstance(root, dict) and top else None
            who = (rec.get("name") if isinstance(rec, dict) else None) or top or fname
            if who not in e["users"]:
                e["users"].append(who)
            if isinstance(owner, dict):
                for f in ("bb", "bbStr"):
                    if isinstance(owner.get(f), dict):
                        e["params"].update(owner[f])
    return out


def literals(dirs, exts):
    lits = set()
    for d in dirs:
        for ext in exts:
            for f in glob.glob(os.path.join(d, "**", "*" + ext), recursive=True):
                text = open(f, encoding="utf-8", errors="replace").read()
                for q in "\"'`":
                    lits.update(re.findall(q + r"((?:[^\\\n" + q + r"]|\\.)*)" + q, text))
    return lits


def users(e):
    u = e["users"]
    return "、".join(u[:4]) + (" 等%d个" % len(u) if len(u) > 4 else "")


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("data_dir")
    ap.add_argument("--prev")
    ap.add_argument("--all", action="store_true")
    ap.add_argument("--src", default=os.path.join(here, "..", "crates", "act3", "src"))
    ap.add_argument("--upstream", help="the Stronghold-Protocol checkout (default: found from DATA_DIR)")
    a = ap.parse_args()

    lits = literals([a.src], [".rs"])
    if not lits:
        sys.exit("no Rust sources under " + a.src)
    up = a.upstream or os.path.join(a.data_dir, "..", "..", "..")
    js = literals([os.path.join(up, "server"), os.path.join(up, "shared")], [".js", ".mjs"])
    if not js:
        sys.exit("no upstream JS under %s (pass --upstream)" % up)
    cur = collect(a.data_dir)
    if not cur:
        sys.exit("no data files under " + a.data_dir)
    prev = collect(a.prev) if a.prev else None
    missing = set()
    for label, keys in cur.items():
        lines = []
        for k, e in keys.items():
            old = prev.get(label, {}).get(k) if prev is not None else None
            if k not in lits and k in js:
                missing.add(k)
                lines.append("  [CHECK]   %s  (%s)" % (k, users(e)))
            elif k not in lits:
                if a.all:
                    lines.append("  [LABEL]   %s  (%s)" % (k, users(e)))
            elif prev is not None and old is None:
                lines.append("  [NEW]     %s  (%s)" % (k, users(e)))
            elif old is not None and old["params"] != e["params"]:
                added, gone = sorted(e["params"] - old["params"]), sorted(old["params"] - e["params"])
                lines.append("  [CHANGED] %s  参数 +%s -%s  (%s)" % (k, added, gone, users(e)))
            elif a.all:
                lines.append("  [OK]      %s" % k)
        n_missing = sum(1 for k in keys if k not in lits and k in js)
        print("%s: %d 个, 待核对 %d" % (label, len(keys), n_missing))
        for line in lines:
            print(line)
    print("\n待核对合计 (去重): %d  %s" % (len(missing), " ".join(sorted(missing))))
    sys.exit(1 if missing else 0)


if __name__ == "__main__":
    main()
