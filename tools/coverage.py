#!/usr/bin/env python3
"""Check game-data keys against the Rust simulator.

    python3 tools/coverage.py DATA_DIR [--prev OLD_DATA_DIR] [--all]

DATA_DIR is <Stronghold-Protocol>/data/versions/<slug>. Commander buffs, marked
effects and skill fields use the runtime registry under --src/band/rules.json.
Prep equipment rules come from --src/effects/items.json.
[UNSUPPORTED] is allowed only for commanders outside solo play.

Other domains use string literals in Rust and upstream JS as a heuristic.
[INDIRECT] describes known records reached by another route. Neither a registry
entry nor a literal proves that the gameplay matches the reference.

[CHECK] exits 1 for unknown consumable buffs or commander rules, solo use of unsupported rules,
unrecognized indirect mappings, or JS keys missing from Rust. --prev reports
new keys and parameter-name changes. --all also lists handled keys and labels
that neither source mentions.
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


def load_rules(src):
    path = os.path.join(src, "band", "rules.json")

    def unique(pairs):
        obj = {}
        for name, value in pairs:
            if name in obj:
                raise ValueError("duplicate key %r" % name)
            obj[name] = value
        return obj

    def text(value):
        return isinstance(value, str) and bool(value.strip())

    try:
        with open(path, encoding="utf-8") as f:
            rules = json.load(f, object_pairs_hook=unique)
        sections = {"buffs", "marks", "unsupported", "fields"}
        if not isinstance(rules, dict) or rules.keys() != sections:
            raise ValueError("expected registry sections " + ", ".join(sorted(sections)))
        for section in sections:
            if not isinstance(rules[section], dict):
                raise ValueError("expected an object for " + section)
        if not rules["buffs"] or not rules["marks"]:
            raise ValueError("empty commander buff or mark registry")
        for key, handlers in rules["buffs"].items():
            if (not text(key) or not isinstance(handlers, dict) or len(handlers) != 1
                    or handlers.keys() - {"action", "passive", "battle"}
                    or not all(map(text, handlers.values()))):
                raise ValueError("invalid buff handlers for %r" % key)
        for section in ("marks", "unsupported"):
            for key, value in rules[section].items():
                if not text(key) or not text(value):
                    raise ValueError("invalid %s entry %r" % (section, key))
        if rules["buffs"].keys() & rules["unsupported"].keys():
            raise ValueError("a buff is both registered and unsupported")
        for field in ("type", "availType", "unlockType", "targetType", "targetFilterType"):
            values = rules["fields"][field]
            if not isinstance(values, list) or not values or not all(map(text, values)):
                raise ValueError("invalid field values for " + field)
        path = os.path.join(src, "effects", "items.json")
        with open(path, encoding="utf-8") as f:
            items = json.load(f, object_pairs_hook=unique)
        if (not isinstance(items, dict) or not items
                or any(not text(k) or not text(v) for k, v in items.items())):
            raise ValueError("invalid equipment registry")
        rules["items"] = items
        return rules
    except (OSError, ValueError, KeyError, TypeError) as exc:
        sys.exit("cannot load registry %s: %s" % (path, exc))


def load_data(data_dir):
    data = {}
    for fname in {"config"} | {name for _, name, _ in FIELDS}:
        path = os.path.join(data_dir, fname + ".json")
        if os.path.isfile(path):
            with open(path, encoding="utf-8") as f:
                data[fname] = json.load(f)
    return data


def collect(data):
    """Retain IDs: different owners of one key may use different handlers."""
    out = collections.OrderedDict()
    for label, fname, path in FIELDS:
        if fname not in data:
            continue
        root = data[fname]
        keys = out.setdefault(label, collections.OrderedDict())
        for value, owner, top in walk(root, path.split("."), None, None):
            if not isinstance(value, str) or not value:
                if fname != "bands" or (value is None and path.endswith((".targetType", ".targetFilterType"))):
                    continue
                value = repr(value)
            e = keys.setdefault(value, {"owners": {}, "params": set()})
            e["owners"][top] = root.get(top, {}) if isinstance(root, dict) else {}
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
                with open(f, encoding="utf-8", errors="replace") as source:
                    text = source.read()
                for q in "\"'`":
                    lits.update(re.findall(q + r"((?:[^\\\n" + q + r"]|\\.)*)" + q, text))
    return lits


# Only known ID routes are indirect. A new consumer of the same buff needs review.
TRAITS = {"149": "3_22", "195": "5_22", "249": "1_12"}


def indirect(data, fname, rid, rec, key, lits):
    def linked(table, owner, effect):
        expected = {table: owner, "effects": effect}
        if fname not in expected or rid != expected[fname]:
            return False
        return [k for k, r in data.get(table, {}).items() if r.get("effectId") == effect] == [owner]

    if key == "bond_layer_char_garrison_bonus":
        events = {(b.get("bbStr") or {}).get("event") for b in rec.get("buffs", []) if b.get("key") == key}
        if ("investShip" in lits and linked("bonds", "investShip", "bondeffect_invest")
                and events == {"SERVER_GAIN"}):
            return "effects.rs invest_repeat (investShip, SERVER_GAIN)"
    elif key == "char_attribute_mul":
        if (fname == "effects" and rec.get("effectType") == "CHAR_MAP"
                and re.fullmatch(r"aceffect_char_[1-4]", rid) and "cultivate" in lits):
            return "potential.js cultivateMul → SimData.cultivate → unit.cult_mul"
        if fname == "garrisons" and rec.get("effectKey") == "GAIN_BUFF" and "GAIN_BUFF" in lits:
            for number, piece in TRAITS.items():
                for tier in ("a", "b"):
                    if (rid == f"garrison_{number}_{tier}" and rec.get("eventType") == "IN_BATTLE"
                            and rec.get("owners") == [f"chess_char_{piece}_{tier}"]):
                        return "sim/content/garrisons.rs GAIN_BUFF"
    else:
        return None
    return ""  # known key, unverified owner or mapping


class Coverage:
    def __init__(self, data, rules, lits, js):
        self.data, self.rules, self.lits, self.js = data, rules, lits, js
        self.active = {}
        self.skills = collections.defaultdict(set)
        self.marks = collections.defaultdict(set)
        self.errors = set()
        # Match Data::band_allowed for every solo mode and follow command tags.
        modes = data.get("config", {}).get("modes", {})
        solo = [k for k, m in modes.items() if m.get("type") == "SINGLE" or k.startswith("mode_single_")]
        for bid, band in data.get("bands", {}).items():
            types = band.get("modeTypeList")
            if types is None or "SINGLE" in types:
                inactive = band.get("inactiveModeIds") or []
                mode = next((m for m in solo if m not in inactive), None)
                if mode or not modes:
                    self.active[bid] = mode or "unknown solo modes"
            for row in [band, *band.get("skills", [])]:
                if row.get("effectId"):
                    self.skills[row["effectId"]].add(bid)
                for buff in row.get("buffs", []):
                    key = buff.get("key")
                    action = rules["buffs"].get(key, {}).get("action")
                    tag = (buff.get("bbStr") or {}).get("tag", (buff.get("bb") or {}).get("tag"))
                    if not key:
                        self.errors.add((bid, "<missing key>", "missing buff key"))
                    elif not tag and action not in {"MarkChess", "MarkTile", "MarkItem"}:
                        continue
                    elif not isinstance(tag, str) or not data.get("effects", {}).get(tag, {}).get("buffs"):
                        self.errors.add((bid, key, f"missing or empty command tag {tag!r}"))
                    else:
                        self.marks[tag].add(bid)

    def classify(self, fname, field, key, rid, rec):
        rules = self.rules
        equipment = fname == "items" or (fname == "effects" and rec.get("effectType") == "EQUIP")
        if equipment and field == "key" and key in rules["items"]:
            return "OK", ""
        if fname == "items" and field == "key" and (rec.get("kind") or "").startswith("consume_on_equip"):
            # A literal in a fixture or battle handler must not count as prep support.
            return "CHECK", "unregistered consumable buff"
        if fname == "bands" and field != "key":
            return ("OK", "") if key in rules["fields"][field] else ("CHECK", "unknown " + field)
        if fname == "bands" or (fname == "effects" and field == "key"
                                and (rec.get("effectType") == "BAND_SKILL" or rid in self.skills or rid in self.marks)):
            if fname == "effects" and rid in self.marks:
                if key not in rules["marks"]:
                    return "CHECK", "unregistered command mark"
                if rid not in self.skills:
                    return "OK", ""
            if key in rules["buffs"]:
                return "OK", ""
            if key not in rules["unsupported"]:
                return "CHECK", "unregistered commander buff"
            owners = [rid] if fname == "bands" else sorted(self.skills.get(rid, ()))
            reason = rules["unsupported"][key]
            enabled = [f"{bid}/{self.active[bid]}" for bid in owners if bid in self.active]
            if enabled or not owners:
                return "CHECK", reason + " — " + (", ".join(enabled) or "unknown commander")
            return "UNSUPPORTED", reason + " (disabled in solo)"
        reason = indirect(self.data, fname, rid, rec, key, self.lits)
        if reason is not None:
            return ("INDIRECT", reason) if reason else ("CHECK", "unverified indirect mapping")
        if key in self.lits:
            return "OK", ""
        return ("CHECK", "JS only") if key in self.js else ("LABEL", "")


def users(names):
    return "、".join(names[:4]) + (" 等%d个" % len(names) if len(names) > 4 else "")


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("data_dir")
    ap.add_argument("--prev")
    ap.add_argument("--all", action="store_true")
    ap.add_argument("--src", default=os.path.join(here, "..", "crates", "act3", "src"))
    ap.add_argument("--upstream", help="the Stronghold-Protocol checkout (default: found from DATA_DIR)")
    a = ap.parse_args()

    rules = load_rules(a.src)
    lits = literals([a.src], [".rs"])
    if not lits:
        sys.exit("no Rust sources under " + a.src)
    up = a.upstream or os.path.join(a.data_dir, "..", "..", "..")
    js = literals([os.path.join(up, "server"), os.path.join(up, "shared")], [".js", ".mjs"])
    if not js:
        sys.exit("no upstream JS under %s (pass --upstream)" % up)
    data = load_data(a.data_dir)
    cur = collect(data)
    if not cur:
        sys.exit("no data files under " + a.data_dir)
    prev = collect(load_data(a.prev)) if a.prev else None
    coverage = Coverage(data, rules, lits, js)
    missing = set()
    for bid, key, reason in sorted(coverage.errors):
        missing.add(key)
        print(f"  [CHECK]   {key} ({bid}) — {reason}")
    for label, fname, path in FIELDS:
        if label not in cur:
            continue
        keys, lines, checks = cur[label], [], set()
        field = path.split(".")[-1]
        for k, e in keys.items():
            groups = collections.defaultdict(list)
            for rid, rec in e["owners"].items():
                result = coverage.classify(fname, field, k, rid, rec)
                name = rec.get("name") if isinstance(rec, dict) else None
                groups[result].append(f"{rid}/{name}" if name else rid or fname)
            for (status, reason), owners in groups.items():
                if status == "CHECK":
                    checks.add(k)
                if status in ("OK", "LABEL") and not a.all:
                    continue
                note = " — " + reason if reason else ""
                lines.append(f"  [{status}] {k} ({users(owners)}){note}")
            old = prev.get(label, {}).get(k) if prev is not None else None
            if prev is not None:
                names = users([name for group in groups.values() for name in group])
                if old is None:
                    lines.append(f"  [NEW]     {k}  ({names})")
                elif old["params"] != e["params"]:
                    added, gone = sorted(e["params"] - old["params"]), sorted(old["params"] - e["params"])
                    lines.append(f"  [CHANGED] {k}  参数 +{added} -{gone}  ({names})")
        missing.update(checks)
        print("%s: %d 个, 待核对 %d" % (label, len(keys), len(checks)))
        for line in lines:
            print(line)
    print("\n待核对合计 (去重):", len(missing), *sorted(missing))
    sys.exit(1 if missing else 0)


if __name__ == "__main__":
    main()
