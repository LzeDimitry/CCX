import json, os, re, time
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from playwright.sync_api import expect, sync_playwright

BASE = "http://ccx.invalid"
HERE = Path(__file__).resolve().parent
BROWSER = os.environ.get("TEST_BROWSER", "chromium")
SAFE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*")
EXTS = {".html", ".js", ".mjs", ".css", ".json", ".map", ".txt", ".svg", ".png", ".jpg", ".jpeg",
        ".gif", ".webp", ".ico", ".woff", ".woff2", ".ttf", ".wasm", ".webmanifest", ".xml"}

def payload(req):
    data = {k: v[-1] for k, v in parse_qs(urlsplit(req.url).query).items()}
    raw = req.post_data or ""
    try:
        body = json.loads(raw) if raw else {}
        data.update(body if isinstance(body, dict) else {})
    except ValueError:
        data.update({k: v[-1] for k, v in parse_qs(raw).items()})
    return data

def row(acct, title, cid):
    return {"id": cid, "kind": "codex", "title": title, "account": acct, "folder": "~",
            "model": "test", "status": "", "updated": int(time.time())}

def static_file(path):
    name = "index.html" if path in ("", "/") else path.lstrip("/")
    fp = HERE / name
    ok = SAFE.fullmatch(name) and ".." not in name and fp.suffix.lower() in EXTS
    return str(fp) if ok and fp.resolve().parent == HERE and fp.is_file() else None

running = set()

def handle(route):
    req, url = route.request, urlsplit(route.request.url)
    if f"{url.scheme}://{url.netloc}" != BASE:
        return route.abort()
    path = url.path
    fixed = {"/api/accounts": {"selected": "A", "accounts": ["A", "B"]},
             "/api/quota": {"plan": "test", "windows": [{"label": "5 год", "used": 36}]}, "/api/work": {"agents": [], "commands": [], "more": False}}
    if path in fixed:
        return route.fulfill(json=fixed[path])
    if path == "/api/chats":
        return route.fulfill(json=[row("A", "Alpha", "same"), row("B", "Beta", "same")])
    if path in ("/api/send", "/api/interrupt"):
        acct = payload(req)["account"]
        (running.add if path == "/api/send" else running.discard)(acct)
        return route.fulfill(json={"ok": True, "interrupted": path == "/api/interrupt"})
    if path == "/api/copy":
        return route.fulfill(json=row(payload(req)["target"], "Transferred", "copied"))
    if path == "/api/messages":
        acct = str(payload(req).get("account", "A"))
        msg = {"seq": 1, "ts": int(time.time()), "text": "Message " + acct, "role": "user"}
        return route.fulfill(json={"messages": [msg], "more": False,
                                   "interruptId": "turn1" if acct in running else None,
                                   "status": "busy" if acct in running else ""})
    if path == "/api/create":
        return route.fulfill(json=row(str(payload(req).get("account", "")), "New chat", "fresh"))
    fp = static_file(path)
    return route.fulfill(path=fp) if fp else route.fulfill(status=404, content_type="text/plain", body="")

def main():
    with sync_playwright() as p:
        browser = getattr(p, BROWSER).launch(args=["--no-sandbox"] if BROWSER == "chromium" else [])
        opts = dict(viewport={"width": 375, "height": 720}, has_touch=True, service_workers="block",
                    **({"is_mobile": True} if BROWSER == "chromium" else {}))
        ctx = browser.new_context(**opts)
        ctx.route("**/*", handle)
        page = ctx.new_page()
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(BASE + "/")
        at = lambda sel: page.locator(sel)
        chat = lambda title: page.locator(".row", has_text=title)
        expect(chat("Alpha")).to_be_visible()
        expect(chat("Beta")).to_have_count(0)
        page.get_by_role("button", name="Додати до обраного. Alpha").tap()
        chat("Alpha").tap()
        expect(page.locator("article", has_text="Message A").first).to_be_visible()
        at("#draft").fill("draft A")
        at("#back").tap()
        at("#profileBtn").tap()
        at(".profileQuota").nth(1).tap()
        expect(at("#profileQuota")).to_contain_text("64%")
        at("dialog[open] [data-account='B']").tap()
        expect(chat("Beta")).to_be_visible()
        expect(chat("Alpha")).to_have_count(0)
        expect(page.get_by_role("button", name="Додати до обраного. Beta")).to_be_visible()
        chat("Beta").tap()
        expect(page.locator("article", has_text="Message B").first).to_be_visible()
        expect(at("#draft")).to_have_value("")
        at("#draft").fill("hello B")
        with page.expect_request(lambda r: "/api/send" in r.url) as sent:
            at("#sendNow").tap()
        assert payload(sent.value).get("account") == "B"
        with page.expect_request(lambda r: "/api/interrupt" in r.url) as stopped:
            at("#stopTurn").tap()
        assert payload(stopped.value)["account"] == "B"
        assert payload(stopped.value)["expected"] == "turn1"
        with page.expect_request(lambda r: "/api/work" in r.url) as worked:
            at("#showWork").tap()
        assert payload(worked.value).get("account") == "B"
        at("#leaveWork").tap()
        at("#back").tap()
        page.reload()
        at("[data-tab=codex]").tap()
        at("#newChat").tap()
        expect(at("#createAccount")).to_have_value("B")
        at("#firstMessage").fill("hello from B")
        with page.expect_request(lambda r: "/api/create" in r.url) as created:
            at("#submitCreate").tap()
        assert payload(created.value).get("account") == "B"
        expect(at("#title")).to_have_text("New chat")
        at("#switchChat").tap()
        expect(at("#transferAccount")).to_have_value("A")
        with page.expect_request(lambda r: "/api/copy" in r.url) as copied:
            at("#transferSubmit").tap()
        data = payload(copied.value)
        assert (data["account"], data["target"], data["id"]) == ("B", "A", "fresh")
        assert "text" not in data
        expect(at("#title")).to_have_text("Transferred")
        expect(at("#switchChat")).to_have_attribute("data-account", "A")
        expect(page.locator("article", has_text="Message A").first).to_be_visible()
        assert not errors, errors
        browser.close()
if __name__ == "__main__":
    main()
