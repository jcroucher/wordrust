"""Generates random Tiptap docs (seeded) for the differential test."""
import json, random, sys
rnd = random.Random(int(sys.argv[1]) if len(sys.argv) > 1 else 7)
MARKS = ["bold", "italic", "code", "strike", "underline", "link"]
WORDS = ["a", "b&c", "<x>", "\"q\"", "it's", "  sp  ", "ü", "🎉", "line"]
def marks():
    out = []
    for m in rnd.sample(MARKS, rnd.randint(0, 3)):
        if m == "link":
            href = rnd.choice(["/a", "https://e.com/?a=1&b=2", "mailto:x@y.z", "javascript:x()", "#frag", "tel:123"])
            attrs = {"href": href}
            if rnd.random() < 0.3: attrs["target"] = rnd.choice([None, "_self"])
            if rnd.random() < 0.3: attrs["rel"] = rnd.choice([None, "nofollow"])
            out.append({"type": "link", "attrs": attrs})
        elif m == "code" and out:
            continue
        else:
            out.append({"type": m})
    if any(m["type"] == "code" for m in out):
        out = [m for m in out if m["type"] in ("code", "link")]
    return out
def inline():
    items = []
    for _ in range(rnd.randint(0, 5)):
        if rnd.random() < 0.12:
            n = {"type": "hardBreak"}
        else:
            n = {"type": "text", "text": " ".join(rnd.choice(WORDS) for _ in range(rnd.randint(1, 3)))}
        m = marks()
        if m: n["marks"] = m
        items.append(n)
    return items
def block(depth=0):
    kinds = ["p", "h", "code", "hr", "img"] + (["ul", "ol", "quote"] if depth < 3 else [])
    k = rnd.choice(kinds)
    if k == "p":
        n = {"type": "paragraph"}; c = inline()
        if c: n["content"] = c
        return n
    if k == "h": return {"type": "heading", "attrs": {"level": rnd.randint(1, 6)}, "content": inline() or [{"type": "text", "text": "h"}]}
    if k == "code":
        n = {"type": "codeBlock", "content": [{"type": "text", "text": rnd.choice(["x < y && z", "fn()\n  {}", "\"s\""])}]}
        if rnd.random() < 0.5: n["attrs"] = {"language": rnd.choice(["rust", "js"])}
        return n
    if k == "hr": return {"type": "horizontalRule"}
    if k == "img":
        a = {"src": rnd.choice(["/m/a.jpg", "https://e.com/i.png?x=1&y=2"])}
        if rnd.random() < 0.6: a["alt"] = rnd.choice(["alt", "\"q\" <a> & b"])
        if rnd.random() < 0.3: a["title"] = "t"
        return {"type": "image", "attrs": a}
    if k in ("ul", "ol"):
        items = [{"type": "listItem", "content": [{"type": "paragraph", "content": inline() or [{"type": "text", "text": "i"}]}] + [block(depth + 1) for _ in range(rnd.randint(0, 1))]} for _ in range(rnd.randint(1, 3))]
        n = {"type": "bulletList" if k == "ul" else "orderedList", "content": items}
        if k == "ol" and rnd.random() < 0.4: n["attrs"] = {"start": rnd.choice([1, 3, 10])}
        return n
    return {"type": "blockquote", "content": [block(depth + 1) for _ in range(rnd.randint(1, 2))]}
for i in range(300):
    doc = {"type": "doc", "content": [block() for _ in range(rnd.randint(1, 6))]}
    json.dump(doc, open(f"tests/fixtures/richtext-random/{i:03d}.json", "w"), ensure_ascii=False)
