//! Local, read-only reports mode for CCX. No network requests and no transcript logging.

use crate::accounts::Account;
use crate::assistant::mask;
use crate::catalog::{self, Chat};
use anyhow::{Result, bail};
use regex::{Captures, Regex};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

macro_rules! rx {
    ($n:ident, $p:expr) => {
        static $n: LazyLock<Regex> = LazyLock::new(|| Regex::new($p).expect("regex"));
    };
}

rx!(
    R_FOCUS,
    r#"\b(?:де|на чому|на чём)\s+(?:(?:ми|я|ти|мы|вы|ви)\s+)?(?:зупин|спин|останов|закінч|зупинял)\w*|\b(?:що|шо|что)\s+(?:там|зараз робиться|зараз робимо|робилось|робили|зроблено|в роботі|далі)\b|\b(?:вибран|поточн|цьому|цього|останн|активн|відкрит)\w*\s+(?:чат|розмов|діалог|сесі)\w*|\b(?:у|в|по|про|із|з|до)\s+(?:чат|чаті|чатах|чату|чатом|чата|розмову|розмові|розмовах|сесії)\b|\b(?:покажи|розкажи|підсумуй|перекажи|нагадай|прочитай|опиши|які|який|знайди)\b.*\b(?:чат|розмов|діалог|сесі)\w*|\b(?:що|шо) (?:по|з) (?:чат|розмов|про[еє]кт)\w*|\b(?:where (?:did we|i) (?:stop|leave off)|current chat|recent chats|selected chat)\b"#
);
rx!(
    R_GROUP,
    r#"\b(?:чати|чатів|чатах|розмови|розмовах|сесіях|chats)\b"#
);
rx!(R_SESSIONS, r#"\b(?:розмов|сесії|сесій|сесіях|sessions)\b"#);
rx!(
    R_AGENT,
    r#"\b(?:(?:суб|під)?агент(?:а|у|и|ів|ом|ам|ами|ах|ов|ы)?|(?:sub)?agents?)\b"#
);
rx!(
    R_COUNTED,
    r#"(\d{1,6})(?:\s*(?:[-–—…]|до)\s*(\d{1,6}))?\s+(?:(?:ост\w*|неактивн\w*|активн\w*)\s+){0,2}(аг[а-яіїєґ]{3,8})\b"#
);
rx!(R_RANGE, r#"(\d{1,6})(?:\s*(?:[-–—…]|до)\s*(\d{1,6}))?"#);
rx!(
    R_NUMBER,
    r#"(\d{1,6})(?:\s*(?:[-–—…]|до)\s*(\d{1,6}))?\s*(?:остан\w*\s+|recent\s+)?(?:(?:суб|під)?агент(?:а|и|ів|ам|ами|ах|ов|ы)?|чат(?:и|ів|ах|ам|ами)?|розмов\w*|сесі\w*|agents?|chats?|sessions?)\b"#
);
rx!(
    R_RECENT,
    r#"\b(?:остан\w*|нещодавн\w*|найнов\w*|recent|latest)\s+(\d{1,6})(?:\s*(?:[-–—…]|до)\s*(\d{1,6}))?"#
);
rx!(R_PAGE, r#"\b(?:сторінк[ауи]|стор\.?|page)\s*(\d{1,6})\b"#);
rx!(
    R_LIST,
    r#"\b(?:список|списком|перелік|по кожному|назви всіх|list)\b"#
);
rx!(
    R_VIEW,
    r#"\b(?:скільки|які|яких|хто|кого|бач\w*|видно|доступ\w*|покажи|є|наявн\w*|see|visible|how many|show|which)\b"#
);
rx!(
    R_CHECK,
    r#"\b(?:витяг\w*|огляд\w*|звіт\w*|перевір\w*|проаналіз\w*|подив\w*|глянь|підсум\w*|переглян\w*|статус\w*|зведен\w*|review|summari[sz]e|check)\b"#
);
rx!(
    R_NAMED,
    r#"\b(?:агент\w*|чат\w*|сесі\w*|розмов\w*)\s+(?:з назвою\s+)?[«"“]([^»"”]+)[»"”]"#
);
rx!(
    R_RESUME,
    r#"\b(?:продовж\w*|віднов\w*|допрац\w*|завис\w*|застряг\w*|перезапуст\w*|незаверш\w*|перерва\w*|збо[їюєм]|resume|stuck|restart)\b"#
);
rx!(
    R_INCOMPLETE,
    r#"\b(?:незавершен\w*|не\s+завершен\w*|не\s+готов\w*|недопрац\w*|incomplete|unfinished)\b"#
);
rx!(R_TASK, r#"\b(?:завдан\w*|задач\w*|tasks?)\b"#);
rx!(
    R_CHILD,
    r#"\b(?:(?:суб|під)агент\w*|підчат\w*|дочірн\w*\s+(?:чат\w*|сесі\w*|агент\w*)|дитяч\w*\s+чат\w*|subagents?|child\w*)\b"#
);
rx!(
    R_ISSUES,
    r#"\b(?:помилк\w*|помил\w*|збо[їю]\w*|перерван\w*|перерва\w*|впав\w*|завис\w*|failed|errors?|interrupted)\b"#
);
rx!(
    R_WORK,
    r#"\b(?:робил\w*|робиться|зробил\w*|зроблено|виконал\w*|виконано|працювал\w*|займал\w*|відбувал\w*|відбулося|відбулось|змінил\w*|створили|зробив|робив|займався|над чим|які зміни|що змінилось|що нового|what did|worked on)\b"#
);
rx!(
    R_HANDOFF,
    r#"\b(?:дороб\w*|заверш\w*|підхоп\w*|допрац\w*|finished|completed)\b"#
);
rx!(
    R_INACTIVE,
    r#"\b(?:не\s*(?:активн\w*|працю\w*|запущен\w*)|простою\w*|inactive|idle|not running)\b"#
);
rx!(
    R_ACTIVE,
    r#"\b(?:активн\w*|працюють|працює|running|active)\b"#
);
rx!(R_ALL, r#"\b(?:всі|усі|всіх|усіх|весь|увесь|all)\b"#);
rx!(R_WHO, r#"\b(?:хто|кого|які|яких|покажи|скільки)\b"#);
rx!(
    R_LATEST,
    r#"\b(?:остан\w*|нещодавн\w*|найнов\w*|recent|latest)\b"#
);
rx!(
    R_LATEST_SINGLE,
    r#"\b(?:останній|останнього|останньому|останнім|latest)\s+(?:агент(?:а|у|і|ом)?|agent)\b"#
);
rx!(R_SHOW, r#"\b(?:покажи|назви|переліч\w*|show)\b"#);
rx!(R_HOW_MANY, r#"\b(?:скільки|how many)\b"#);
rx!(R_CREATE_WORD, r#"\bствор\w*"#);
rx!(
    R_CREATE_OTHER,
    r#"\b(?:запусти\w*|додай|create|launch|як працює|що таке|як налаштувати|як зробити)\b"#
);
rx!(R_VERIFY_NUM, r#"^перевір\w*\s+\d+(?:\s*[-–—]\s*\d+)?$"#);
rx!(
    R_VERIFY_ALL,
    r#"\b(?:перевір\w*|покажи|продовж\w*)\s+(?:всіх|усіх)$"#
);
rx!(R_PROV_CODEX, r#"\b(?:codex|кодекс\w*)\b"#);
rx!(
    R_PROV_OPENCODE,
    r#"\b(?:open\s?code|опенкод\w*|deepseek|д[іи]пс[іи]к\w*)\b"#
);
rx!(
    R_NAV_PAGE,
    r#"^(?:покажи\s+)?(?:сторінк[уа]|стор\.?|page)\s*(\d{1,6})$"#
);
rx!(
    R_REF,
    r#"\b(?:решт\w*|інш\w*|остальн\w*|цих|них|їх|вони|ними|попередн\w*|тих|те саме|ті самі|з них|цього списку)\b"#
);
rx!(
    R_REFRESH,
    r#"^(?:(?:а|ну|ок|тоді|давай|будь ласка)[, ]+)*(?:перевір\w*|онови\w*|повтори\w*|ще раз|заново)(?: (?:перевір\w*|їх|цих|тих|ті|всіх|усіх|же|ж|самі|самих|попередн\w*|той|самий|список|агент\w*|чат\w*|ще раз|знову|заново|\d+))*$"#
);
rx!(
    R_UNCONFIRMED,
    r#"\b(?:не\s*підтверджен\w*|без\s+підтвердження|непідтверджен\w*)\b"#
);
rx!(
    R_DONE_ASK,
    r#"\b(?:які|хто|покажи|назви)\b.*\b(?:заверш\w*|готов\w*|виконав\w*)\b"#
);
rx!(
    R_ISSUES_WORD,
    r#"\b(?:перерва\w*|помил\w*|збо\w*|впав\w*|впали|завис\w*)\b"#
);
rx!(
    R_RESOLVED_WORD,
    r#"\b(?:доробив|доробила|доробили|підхоп\w*|дороблено)\b"#
);
rx!(
    R_NEEDS_WORD,
    r#"\b(?:потребу\w*\s+уваги|пнути|продовж\w*|віднов\w*|незаверш\w*|не\s+заверш\w*|не\s+готов\w*|залиш\w*|що\s+далі|кого\s+ще|кого\s+саме|які\s+саме|хто\s+саме|якого\s+саме|що\s+з\s+ним)\b"#
);
rx!(
    R_NO_REPLY_REF,
    r#"\b(?:не\s+відпові\w*|без\s+відповіді|не\s+здав\w*\s+звіт)\b"#
);
rx!(
    R_REST_FULL,
    r#"^(?:покажи|назви|перелічи)\s+(?:решту|інших|решту\s+\d+)$"#
);
rx!(
    R_ALLOWED_REF,
    r#"\b(?:інш\w*|решт\w*|остальн\w*|всі|усі|заверш\w*|закінч\w*|готов\w*|статус\w*|відпові\w*|скільки|зроб\w*|викона\w*|агент\w*|чат\w*|хто|кого)\b"#
);
rx!(
    R_DONE_REF,
    r#"\b(?:заверш\w*|закінч\w*|готов\w*|викона\w*)\b"#
);
rx!(
    R_SUMMARY_FULL,
    r#"^(?:(?:а|ок|ну|тобто|і|виходить|значить|то|то що|тоді)[, ]+)*(?:всі|усі|все|усе|скільки|хто|чи всі|завершені|готові|впевнений|ти впевнений|точно)(?: (?:вже|точно|заверш\w*|зроб\w*|закінч\w*|готов\w*|відповіли|роботу|завдання|\d+))*$"#
);

rx!(
    R_PEND,
    r#"(?i)\b(?:залиш\w*|незаверш\w*|не встиг\w*|наступний крок|потрібн\w*|треба|бракує|очікую|не вдалося|далі|todo|pending|still need|needs? to|remaining|blocked)\b"#
);
rx!(
    R_UNCERT,
    r#"(?i)\b(?:не|ні|якщо|ще|поки|можливо|майже|частково|лише|замість|без|хочу|планую|спробую|not|never|only|without|if|partially|almost|failed|will|try|would|could)\b|[?]"#
);
rx!(
    R_DONE,
    r#"(?i)^(?:(?:заверш|дороб|виправ|полагод|зроб|створ|віднов|перевір)(?:ив|ила|или|лено|лений|лена|лені|ено|ений|ена|ені)|(?:викона|реалізува|налаштува|дода|онови)(?:в|ла|ли|но|ний|на|ні)|оновлено|реалізовано|налаштовано|пройшли|готово|працює|fixed|implemented|completed|finished|resolved|added|passed|verified|shipped|done)$"#
);
rx!(
    R_TEST,
    r#"(?i)\b(?:перевір|протест|тест|test|verif|check)\w*"#
);
rx!(
    R_TEST_DONE,
    r#"(?i)\b(?:додав|виправив|реалізував|implemented|fixed|added)\b"#
);
rx!(R_ART, r#"[a-z0-9_-]"#);
rx!(R_SPEC, r#"[-_0-9]"#);
rx!(
    R_VERB_LIST,
    r#"(?i)\b(?:і|та|and)\s+(?:[а-яіїєґ]+ти|add|fix|test|verify)\b"#
);
rx!(R_DONEWORD, r#"\w+"#);
rx!(R_TERMWORD, r#"[\w-]{3,}"#);
rx!(R_CYR, r#"^[а-яіїєґ]+$"#);
rx!(
    R_CYR_SUFFIX,
    r#"(?:ами|ові|ого|ому|ою|ий|их|ів|[аеиуіяю])$"#
);
rx!(R_FENCE, r#"(?s:```.*?(?:```|\z))|(?s:~~~.*?(?:~~~|\z))"#);
rx!(
    R_INLINE_KEY,
    r#"`([A-Z]{1,8}|Enter|Tab|Esc|Space|Ctrl|Shift|ccx)`"#
);
rx!(R_INLINE, r#"`[^`\n]+`|!?\[([^\]]*)\]\([^)]+\)"#);
rx!(
    R_SENS,
    r#"(?i)(?:password|token|secret|authorization|api[_ -]?key|пароль|токен|private key|bearer)\b|^\s*(?:[$>]|\w+=)"#
);

static IGNORE: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "що про під час ще між для при або над тут цей цю лише уже вже треба після для того але поки саме було щоб можна далі кодекс codex deepseek opencode agent агент чат проєкт проект task the and for from with has was are this now still need next"
        .split_whitespace().collect()
});
const VERBS: &[&str] = &[
    "виправ",
    "створ",
    "дода",
    "зроб",
    "дороб",
    "заверш",
    "реаліз",
    "перевір",
    "протест",
    "полагод",
    "віднов",
    "планую",
    "залиш",
    "потріб",
    "викона",
    "налашт",
    "онови",
    "оновл",
    "працю",
    "готов",
    "можна",
    "браку",
    "запус",
    "завдан",
    "помил",
    "продовж",
    "implement",
    "finish",
    "complet",
    "add",
    "fix",
    "verify",
    "resolve",
    "verified",
    "passed",
    "pending",
    "done",
];
const CODEX_SQL: &str = "SELECT json_extract(i.item_json, '$.text'), t.completed_at FROM thread_turns t LEFT JOIN thread_items i ON i.thread_id=t.thread_id AND i.turn_id=t.turn_id AND i.item_id=t.final_agent_item_id AND i.item_type='agentMessage' AND json_valid(i.item_json) AND json_extract(i.item_json,'$.phase')='final_answer' WHERE t.thread_id=?1 AND t.status='completed' ORDER BY t.rollout_ordinal DESC LIMIT ?2";
const OPENCODE_SQL: &str = "SELECT CASE WHEN json_valid(data) AND json_extract(data,'$.finish')='stop' THEN json_extract(data,'$.content') END, time_updated FROM session_message WHERE session_id=?1 AND type='assistant' AND CASE WHEN json_valid(data) THEN json_extract(data,'$.finish') IS NOT 'tool-calls' ELSE 1 END ORDER BY seq DESC LIMIT ?2";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn cancelled(c: &AtomicBool) -> bool {
    c.load(Ordering::Relaxed)
}
fn stop(c: &AtomicBool) -> Result<()> {
    if cancelled(c) {
        bail!("cancelled");
    }
    Ok(())
}
fn norm(q: &str) -> String {
    q.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_matches(|c| matches!(c, ' ' | '.' | '?' | '!'))
        .to_string()
}
fn fmt_time(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%d.%m.%Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
type ChatKey = (String, String, Account);
fn key(c: &Chat) -> ChatKey {
    (c.kind.clone(), c.id.clone(), c.account)
}
fn account_from_str(s: Option<&str>) -> Account {
    s.and_then(Account::parse).unwrap_or_default()
}
fn title(c: &Chat) -> &str {
    let t = c.title.trim();
    if t.is_empty() { "Без назви" } else { t }
}
fn label_chat(s: &str) -> &'static str {
    match s {
        "running" => "Працює",
        "failed" => "Помилка",
        "interrupted" => "Перервано",
        "answered" => "Відповів",
        _ => "Невідомо",
    }
}
fn label_follow(s: &str) -> &'static str {
    match s {
        "running" => "Працює",
        "failed" => "Помилка",
        "interrupted" => "Перервано",
        "answered" => "Відповіли",
        "resolved" => "Можливо, доробив інший агент",
        "idle" => "Не працює",
        _ => "Невідомий статус",
    }
}
fn source_name(k: &str) -> &'static str {
    if k == "codex" { "Codex" } else { "OpenCode" }
}
fn pairs_json(chats: &[Chat]) -> Vec<Value> {
    chats
        .iter()
        .map(|c| {
            if c.account == Account::A {
                json!([c.kind, c.id])
            } else {
                json!([c.kind, c.id, c.account.label()])
            }
        })
        .collect()
}
fn pairs_from_value(v: &Value) -> Vec<ChatKey> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let a = p.as_array()?;
                    Some((
                        a.first()?.as_str()?.to_string(),
                        a.get(1)?.as_str()?.to_string(),
                        account_from_str(a.get(2).and_then(Value::as_str)),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}
fn providers(q: &str) -> Vec<&'static str> {
    let mut v = Vec::new();
    if R_PROV_CODEX.is_match(q) {
        v.push("codex");
    }
    if R_PROV_OPENCODE.is_match(q) {
        v.push("opencode");
    }
    v
}
fn direction(q: &str) -> Option<&'static str> {
    for (k, p) in [
        ("codex", r"\b(?:codex|кодекс\w*)\b"),
        (
            "opencode",
            r"\b(?:open\s?code|опенкод\w*|deepseek|д[іи]пс[іи]к\w*)\b",
        ),
    ] {
        let h = R_HANDOFF.as_str();
        if Regex::new(&format!(r"{h}\s+{p}"))
            .map(|r| r.is_match(q))
            .unwrap_or(false)
        {
            return Some(k);
        }
        if Regex::new(&format!(r"{p}\s+(?:вже\s+)?{h}"))
            .map(|r| r.is_match(q))
            .unwrap_or(false)
        {
            return Some(k);
        }
    }
    None
}

struct Dbs {
    codex: Option<Connection>,
    others: HashMap<Account, Connection>,
    opencode: Option<Connection>,
}
fn ro(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = c.busy_timeout(Duration::from_millis(150));
    Some(c)
}
fn has_table(c: &Connection, name: &str) -> bool {
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}
fn stamp(t: i64) -> i64 {
    if t > 1_000_000_000_000 { t / 1000 } else { t }
}
fn codex_db(path: &Path) -> Option<Connection> {
    ro(path).filter(|db| has_table(db, "thread_turns"))
}
impl Dbs {
    fn open() -> Self {
        let (_, history, opencode) = catalog::paths();
        let mut db = Self::open_at(&history, None, &opencode);
        for a in Account::ALL.into_iter().skip(1) {
            if a.available()
                && let Some(conn) = codex_db(&a.home().join("thread_history_1.sqlite"))
            {
                db.others.insert(a, conn);
            }
        }
        db
    }
    fn open_at(history: &Path, history_b: Option<&Path>, opencode: &Path) -> Self {
        let opencode = ro(opencode)
            .filter(|db| has_table(db, "session_message") && has_table(db, "session_v2"));
        Dbs {
            codex: codex_db(history),
            others: history_b
                .and_then(codex_db)
                .map(|db| (Account::B, db))
                .into_iter()
                .collect(),
            opencode,
        }
    }
    fn outcome(&self, chat: &Chat) -> (String, Option<i64>) {
        let hit: Option<(Option<String>, Option<i64>, Option<String>)> = if chat.kind == "codex" {
            let db = if chat.account == Account::A {
                self.codex.as_ref()
            } else {
                self.others.get(&chat.account)
            };
            db.and_then(|db| {
                let mut st = db.prepare("SELECT status, completed_at FROM thread_turns WHERE thread_id=?1 ORDER BY rollout_ordinal DESC LIMIT 1").ok()?;
                st.query_row(params![chat.id], |r| Ok((r.get(0)?, r.get(1)?, None))).ok()
            })
        } else if chat.kind == "opencode" {
            self.opencode.as_ref().and_then(|db| {
                let mut st = db.prepare("SELECT idle_outcome,time_idle,(SELECT CASE WHEN json_valid(data) THEN json_extract(data,'$.finish') END FROM session_message WHERE session_id=s.id AND type='assistant' ORDER BY seq DESC LIMIT 1) FROM session_v2 s WHERE id=?1").ok()?;
                st.query_row(params![chat.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok()
            })
        } else {
            None
        };
        let Some((out, time, finish)) = hit else {
            return ("unknown".into(), None);
        };
        let out = out.unwrap_or_default();
        if !matches!(
            out.as_str(),
            "failed" | "interrupted" | "succeeded" | "completed"
        ) {
            return ("unknown".into(), None);
        }
        let time = time.filter(|t| *t > 0).map(stamp);
        let mut state = if matches!(out.as_str(), "succeeded" | "completed") {
            "answered".to_string()
        } else {
            out
        };
        if chat.kind == "opencode" && state == "answered" && finish.as_deref() != Some("stop") {
            state = if finish.as_deref() == Some("error") {
                "failed".into()
            } else {
                "unknown".into()
            };
        }
        (state, time)
    }
    fn records(&self, chat: &Chat, limit: i64) -> Vec<(i64, String)> {
        let mut out = Vec::new();
        if chat.kind == "codex" {
            let db = if chat.account == Account::A {
                self.codex.as_ref()
            } else {
                self.others.get(&chat.account)
            };
            let Some(db) = db else {
                return out;
            };
            let Ok(mut st) = db.prepare(CODEX_SQL) else {
                return out;
            };
            let Ok(mut rows) = st.query(params![chat.id, limit]) else {
                return out;
            };
            while let Ok(Some(r)) = rows.next() {
                let raw: Option<String> = r.get(0).unwrap_or(None);
                let st: Option<i64> = r.get(1).unwrap_or(None);
                if let (Some(raw), Some(st)) = (raw, st)
                    && st > 0
                    && !raw.trim().is_empty()
                {
                    out.push((stamp(st), raw));
                }
            }
        } else if chat.kind == "opencode" {
            let Some(db) = &self.opencode else {
                return out;
            };
            let Ok(mut st) = db.prepare(OPENCODE_SQL) else {
                return out;
            };
            let Ok(mut rows) = st.query(params![chat.id, limit]) else {
                return out;
            };
            while let Ok(Some(r)) = rows.next() {
                let raw: Option<String> = r.get(0).unwrap_or(None);
                let ts: Option<i64> = r.get(1).unwrap_or(None);
                let (Some(raw), Some(ts)) = (raw, ts) else {
                    continue;
                };
                if ts <= 0 {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                let Some(arr) = v.as_array() else {
                    continue;
                };
                let mut texts = Vec::new();
                for p in arr {
                    if p.get("type").and_then(Value::as_str) != Some("text") {
                        continue;
                    }
                    if p.get("synthetic").and_then(Value::as_bool).unwrap_or(false)
                        || p.get("ignored").and_then(Value::as_bool).unwrap_or(false)
                    {
                        continue;
                    }
                    if let Some(t) = p.get("text").and_then(Value::as_str) {
                        texts.push(t);
                    }
                }
                let raw = texts.join("\n");
                if !raw.trim().is_empty() {
                    out.push((stamp(ts), raw));
                }
            }
        }
        out
    }
}
fn messages_answer(chat: &Chat) -> Option<String> {
    let msgs = catalog::messages(chat).ok()?;
    let mut ans = None;
    for m in msgs {
        if m.text.trim().is_empty() || m.role.eq_ignore_ascii_case("user") {
            continue;
        }
        ans = Some(m.text);
    }
    ans
}

fn excerpt(text: &str) -> String {
    let t = R_FENCE.replace_all(text, " ");
    let t = R_INLINE_KEY.replace_all(&t, "$1");
    let t = R_INLINE.replace_all(&t, |c: &Captures| {
        c.get(1)
            .map(|m| m.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(" ")
            .to_string()
    });
    let mut lines = Vec::new();
    for raw in t.lines() {
        if R_SENS.is_match(raw) {
            continue;
        }
        lines.push(raw.trim_matches(|c| matches!(c, ' ' | '*' | '#' | '\t')));
    }
    let clean = mask(&lines.join(" "))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= 360 {
        return clean;
    }
    let head: String = chars[..210].iter().collect();
    let head = head
        .rsplit_once(' ')
        .map(|(a, _)| a)
        .unwrap_or(&head)
        .to_string();
    let tail: String = chars[chars.len() - 140..].iter().collect();
    let tail = tail
        .split_once(' ')
        .map(|(_, b)| b)
        .unwrap_or(&tail)
        .to_string();
    format!("{head} … {tail}")
}

fn terms(text: &str) -> HashSet<String> {
    let lower = text.to_lowercase();
    let mut out = HashSet::new();
    for m in R_TERMWORD.find_iter(&lower) {
        let w = m.as_str();
        if IGNORE.contains(w)
            || w.chars().all(|c| c.is_numeric())
            || VERBS.iter().any(|v| w.starts_with(v))
        {
            continue;
        }
        let mut w = w.to_string();
        if w.chars().count() > 5 && R_CYR.is_match(&w) {
            w = R_CYR_SUFFIX.replace(&w, "").to_string();
        }
        out.insert(w);
    }
    out
}
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\n' {
            if !cur.trim().is_empty() {
                out.push(cur.trim().to_string());
            }
            cur.clear();
            while matches!(it.peek(), Some('\n')) {
                it.next();
            }
            continue;
        }
        cur.push(c);
        if matches!(c, '.' | '!' | '?' | ';') && matches!(it.peek(), Some(n) if n.is_whitespace()) {
            while matches!(it.peek(), Some(n) if n.is_whitespace()) {
                it.next();
            }
            if !cur.trim().is_empty() {
                out.push(cur.trim().to_string());
            }
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}
fn specific(path: &str) -> Option<PathBuf> {
    let s = path.trim();
    if s.is_empty() {
        return None;
    }
    let p: PathBuf = Path::new(s).components().as_path().to_path_buf();
    let home: PathBuf = crate::home().components().as_path().to_path_buf();
    if p == home || p == Path::new("/tmp") || p == Path::new("/") || p == Path::new("/work") {
        None
    } else {
        Some(p)
    }
}
fn is_anc(a: &Path, b: &Path) -> bool {
    a != b && b.starts_with(a)
}
fn compatible(l: Option<&Path>, r: Option<&Path>) -> bool {
    match (l, r) {
        (Some(a), Some(b)) if a != b => is_anc(a, b) || is_anc(b, a),
        _ => true,
    }
}
fn matches_line(
    left: Option<&Path>,
    right: Option<&Path>,
    target: &str,
    sentence: &str,
    task: &HashSet<String>,
) -> bool {
    let sent = terms(sentence);
    let common: HashSet<String> = task.intersection(&sent).cloned().collect();
    if common.is_empty() || common.len() * 3 < task.len() * 2 {
        return false;
    }
    let tt = R_TEST.is_match(target);
    let st = R_TEST.is_match(sentence);
    if tt != st && (!R_TEST_DONE.is_match(sentence) || tt) {
        return false;
    }
    if task.difference(&common).any(|t| R_ART.is_match(t)) {
        return false;
    }
    if common.len() == 1 {
        let token = common.iter().next().unwrap();
        let same = matches!((left, right), (Some(a), Some(b)) if a == b);
        if !(same && R_SPEC.is_match(token)) {
            return false;
        }
    }
    true
}
#[derive(Clone)]
struct Proof {
    by: String,
    time: i64,
    result: String,
}
fn evidence(
    old: &Chat,
    answer: &str,
    state: &str,
    since: Option<i64>,
    later: &[(i64, Chat, String)],
) -> Option<Proof> {
    let since = since.filter(|s| *s > 0)?;
    if !matches!(state, "answered" | "interrupted" | "failed") {
        return None;
    }
    let target = if state == "answered" {
        let pending: Vec<String> = sentences(answer)
            .into_iter()
            .filter(|s| R_PEND.is_match(s))
            .collect();
        if pending.len() != 1 {
            return None;
        }
        pending[0].clone()
    } else {
        old.title.clone()
    };
    if R_VERB_LIST.is_match(&target) {
        return None;
    }
    let task = terms(&target);
    if task.is_empty() {
        return None;
    }
    let left = specific(&old.detail);
    for (st, new, text) in later {
        if *st <= since {
            break;
        }
        if old.kind == new.kind {
            continue;
        }
        let right = specific(&new.detail);
        if !compatible(left.as_deref(), right.as_deref()) {
            continue;
        }
        let matched: Vec<String> = sentences(text)
            .into_iter()
            .filter(|line| matches_line(left.as_deref(), right.as_deref(), &target, line, &task))
            .collect();
        if matched
            .iter()
            .any(|l| R_UNCERT.is_match(l) || R_PEND.is_match(l))
        {
            return None;
        }
        for line in matched {
            if !R_DONEWORD
                .find_iter(&line)
                .any(|w| R_DONE.is_match(w.as_str()))
            {
                continue;
            }
            let by = if new.kind == "codex" {
                "Codex".to_string()
            } else if new.model.to_lowercase().contains("deepseek") {
                "DeepSeek".to_string()
            } else {
                "OpenCode".to_string()
            };
            return Some(Proof {
                by,
                time: *st,
                result: line.chars().take(240).collect(),
            });
        }
    }
    None
}

#[derive(Clone)]
struct Item {
    chat: Chat,
    state: String,
    answer: Option<String>,
    answered_at: Option<i64>,
    later: Option<Proof>,
}
fn analyze(selected: &[Chat], all: &[Chat], cancel: &AtomicBool) -> Result<Vec<Item>> {
    stop(cancel)?;
    let dbs = Dbs::open();
    let mut pool = all.to_vec();
    let mut seen: HashSet<ChatKey> = all.iter().map(key).collect();
    for c in selected {
        if seen.insert(key(c)) {
            pool.push(c.clone());
        }
    }
    let mut states: HashMap<ChatKey, String> = HashMap::new();
    let mut times: HashMap<ChatKey, i64> = HashMap::new();
    for c in &pool {
        stop(cancel)?;
        let k = key(c);
        let (mut st, t) = dbs.outcome(c);
        if c.busy {
            st = "running".into();
        }
        states.insert(k.clone(), st);
        if let Some(t) = t {
            times.insert(k, t);
        }
    }
    let mut oldest = i64::MAX;
    for c in selected {
        if let Some(t) = times.get(&key(c)) {
            oldest = oldest.min(*t);
        }
    }
    let mut later: Vec<(i64, Chat, String)> = Vec::new();
    if oldest < i64::MAX {
        for c in &pool {
            stop(cancel)?;
            let k = key(c);
            if states.get(&k).map(String::as_str) != Some("answered") {
                continue;
            }
            let Some(t) = times.get(&k).copied() else {
                continue;
            };
            if t <= oldest {
                continue;
            }
            stop(cancel)?;
            for (ts, raw) in dbs.records(c, 3) {
                if ts > oldest {
                    later.push((ts, c.clone(), excerpt(&raw)));
                }
            }
        }
    }
    later.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out = Vec::with_capacity(selected.len());
    for c in selected {
        stop(cancel)?;
        let k = key(c);
        let state = if c.busy {
            "running".to_string()
        } else {
            states.get(&k).cloned().unwrap_or_else(|| "unknown".into())
        };
        let mut answer = None;
        let mut answered_at = None;
        if state == "answered" {
            let recs = dbs.records(c, 1);
            if let Some((ts, raw)) = recs.into_iter().next() {
                answered_at = Some(ts);
                let e = excerpt(&raw);
                if !e.is_empty() {
                    answer = Some(e);
                }
            } else if let Some(raw) = messages_answer(c) {
                answered_at = Some(c.updated);
                let e = excerpt(&raw);
                if !e.is_empty() {
                    answer = Some(e);
                }
            }
        }
        let since = times.get(&k).copied();
        let proof = evidence(c, answer.as_deref().unwrap_or(""), &state, since, &later);
        out.push(Item {
            chat: c.clone(),
            state,
            answer,
            answered_at,
            later: proof,
        });
    }
    Ok(out)
}

#[derive(Clone)]
struct Scope {
    limit: Option<usize>,
    provider: Option<&'static str>,
    active: bool,
    inactive: bool,
    intent: &'static str,
    page: usize,
    children: bool,
}
#[derive(Clone)]
struct Num {
    a: i64,
    b: Option<i64>,
    start: usize,
    end: usize,
}
struct Page {
    n: usize,
    start: usize,
    end: usize,
}
fn start_ok(text: &str, pos: usize) -> bool {
    match text[..pos].chars().next_back() {
        Some(c) => !(c.is_alphanumeric() || c == '_' || c == '.' || c == '№' || c == '#'),
        None => true,
    }
}
fn end_ok(text: &str, pos: usize) -> bool {
    match text[pos..].chars().next() {
        Some(c) => !(c.is_alphanumeric() || c == '_' || c == '.'),
        None => true,
    }
}
fn extract_num(c: &Captures, text: &str, check_start: bool, check_end: bool) -> Option<Num> {
    let m = c.get(0)?;
    if check_start && !start_ok(text, c.get(1)?.start()) {
        return None;
    }
    if check_end && !end_ok(text, m.end()) {
        return None;
    }
    Some(Num {
        a: c.get(1)?.as_str().parse().ok()?,
        b: c.get(2).and_then(|x| x.as_str().parse().ok()),
        start: m.start(),
        end: m.end(),
    })
}
fn find_range(text: &str) -> Option<Num> {
    R_RANGE
        .captures_iter(text)
        .find_map(|c| extract_num(&c, text, true, true))
}
fn number_match(q: &str) -> Option<Num> {
    R_NUMBER
        .captures_iter(q)
        .find_map(|c| extract_num(&c, q, true, false))
}
fn recent_match(q: &str) -> Option<Num> {
    R_RECENT
        .captures_iter(q)
        .find_map(|c| extract_num(&c, q, false, true))
}
fn counted_agents(q: &str) -> Option<Num> {
    for c in R_COUNTED.captures_iter(q) {
        if !start_ok(q, c.get(1)?.start()) {
            continue;
        }
        let m = c.get(0)?;
        if near_agent(c.get(3)?.as_str()) {
            return Some(Num {
                a: c.get(1)?.as_str().parse().ok()?,
                b: c.get(2).and_then(|x| x.as_str().parse().ok()),
                start: m.start(),
                end: m.end(),
            });
        }
    }
    None
}
fn near_agent(word: &str) -> bool {
    const FORMS: [&str; 6] = [
        "агентів",
        "агентах",
        "агентами",
        "агенти",
        "агента",
        "агентам",
    ];
    if !word.starts_with("аг") {
        return false;
    }
    let w: Vec<char> = word.chars().collect();
    for form in FORMS {
        let f: Vec<char> = form.chars().collect();
        if w.len().abs_diff(f.len()) > 1 {
            continue;
        }
        let n = w.len().min(f.len());
        let i = (0..n).find(|&i| w[i] != f[i]).unwrap_or(n);
        let ws = |a: usize| w.get(a..).unwrap_or(&[]);
        let fs = |a: usize| f.get(a..).unwrap_or(&[]);
        if ws(i + 1) == fs(i + 1) || ws(i) == fs(i + 1) || ws(i + 1) == fs(i) {
            return true;
        }
        let wr: Vec<char> = ws(i).iter().take(2).rev().copied().collect();
        let fr: Vec<char> = fs(i).iter().take(2).copied().collect();
        if wr == fr && ws(i + 2) == fs(i + 2) {
            return true;
        }
    }
    false
}
fn overview(q0: &str) -> Option<Scope> {
    let q = norm(q0);
    if q.is_empty() {
        return None;
    }
    let work = R_WORK.is_match(&q) || R_TASK.is_match(&q);
    let create = R_CREATE_OTHER.is_match(&q)
        || R_CREATE_WORD
            .find_iter(&q)
            .any(|m| m.as_str() != "створили");
    if create || R_NAMED.is_match(&q) {
        return None;
    }
    let prov = providers(&q);
    let handoff = prov.len() == 2 && R_HANDOFF.is_match(&q);
    let counted = if work || R_CHECK.is_match(&q) || R_FOCUS.is_match(&q) || R_ISSUES.is_match(&q) {
        counted_agents(&q)
    } else {
        None
    };
    let agent = R_AGENT.is_match(&q) || counted.is_some();
    let children = R_CHILD.is_match(&q);
    let incomplete = R_INCOMPLETE.is_match(&q);
    let task = R_TASK.is_match(&q);
    let group = R_GROUP.is_match(&q) || R_SESSIONS.is_match(&q);
    let latest = R_LATEST.is_match(&q);
    let inactive = R_INACTIVE.is_match(&q);
    let active = !inactive && R_ACTIVE.is_match(&q);
    let issues = R_ISSUES.is_match(&q);
    let resume = R_RESUME.is_match(&q) || incomplete;
    let check = R_CHECK.is_match(&q) || issues;
    let page = R_PAGE.captures(&q).and_then(|c| {
        Some(Page {
            n: c.get(1)?.as_str().parse().ok()?,
            start: c.get(0)?.start(),
            end: c.get(0)?.end(),
        })
    });
    let listing = R_LIST.is_match(&q) || page.is_some();
    let all_rows = R_ALL.is_match(&q);
    let mut number = number_match(&q).or_else(|| counted.clone());
    let recent = recent_match(&q);
    if let Some(r) = &recent
        && (agent
            || group
            || inactive
            || active
            || resume
            || handoff
            || task
            || children
            || issues
            || q[r.end..].trim().is_empty())
    {
        number = Some(r.clone());
    }
    if number.is_none()
        && let Some(p) = &page
    {
        number = find_range(&q[..p.start]);
    }
    if number.is_none()
        && page.is_none()
        && (agent
            || group
            || handoff
            || task
            || children
            || issues
            || listing
            || active
            || inactive
            || (check && (active || inactive || resume))
            || R_VERIFY_NUM.is_match(&q))
    {
        number = find_range(&q);
    }
    let page_full = page
        .as_ref()
        .map(|p| p.start == 0 && p.end == q.len())
        .unwrap_or(false);
    let first = agent
        || group
        || task
        || children
        || handoff
        || number.is_some()
        || page_full
        || work
        || listing
        || all_rows
        || issues
        || active
        || inactive
        || (resume
            && (R_WHO.is_match(&q) || task || children || incomplete || R_VIEW.is_match(&q)))
        || (all_rows && R_VERIFY_ALL.is_match(&q));
    if !first {
        return None;
    }
    let number_full = number
        .as_ref()
        .map(|n| n.start == 0 && n.end == q.len())
        .unwrap_or(false);
    let second = handoff
        || work
        || latest
        || inactive
        || active
        || check
        || resume
        || listing
        || all_rows
        || children
        || R_VIEW.is_match(&q)
        || R_AGENT.find(&q).map(|m| m.as_str() == q).unwrap_or(false)
        || (agent && R_FOCUS.is_match(&q))
        || number_full;
    if !second {
        return None;
    }
    let mut intent = "review";
    if work && !handoff && !resume && !q.contains("скільки") {
        intent = "work";
    } else if !handoff && !resume {
        if listing || (!check && (active || inactive || R_SHOW.is_match(&q))) {
            intent = "list";
        } else if !check && !latest && number.is_none() && !(agent && R_FOCUS.is_match(&q)) {
            intent = "count";
        }
        if R_HOW_MANY.is_match(&q) {
            intent = "count";
        }
    }
    let limit = if let Some(n) = &number {
        Some(n.a.max(1).max(n.b.unwrap_or(0)) as usize)
    } else if !all_rows && R_LATEST_SINGLE.is_match(&q) {
        Some(1)
    } else if !all_rows && (intent == "review" || intent == "work" || latest) {
        Some(if handoff { 20 } else { 10 })
    } else {
        None
    };
    Some(Scope {
        limit,
        provider: if prov.len() == 1 { Some(prov[0]) } else { None },
        active,
        inactive,
        intent,
        page: page.as_ref().map(|p| p.n.max(1)).unwrap_or(1),
        children,
    })
}
fn batch_rows(rows: &[Chat], s: &Scope) -> Vec<Chat> {
    let mut out = Vec::new();
    for r in rows {
        if s.provider.map(|p| p != r.kind).unwrap_or(false) {
            continue;
        }
        if s.active && !r.busy {
            continue;
        }
        if s.inactive && r.busy {
            continue;
        }
        if s.children && !r.child {
            continue;
        }
        out.push(r.clone());
        if s.limit.map(|n| out.len() >= n).unwrap_or(false) {
            break;
        }
    }
    out
}
fn list_command(s: &Scope) -> String {
    let mut w = vec!["Список".to_string()];
    if let Some(n) = s.limit {
        w.push(n.to_string());
    }
    if s.active {
        w.push("активних".into());
    }
    if s.inactive {
        w.push("неактивних".into());
    }
    w.push(if s.children {
        "субагентів".into()
    } else {
        "агентів".into()
    });
    if let Some(p) = s.provider {
        w.push(if p == "codex" {
            "Codex".into()
        } else {
            "OpenCode".into()
        });
    }
    if s.page > 1 {
        w.push(format!("сторінка {}", s.page));
    }
    w.join(" ")
}
fn inventory(rows: &[Chat]) -> String {
    let codex = rows.iter().filter(|r| r.kind == "codex").count();
    let oc = rows.iter().filter(|r| r.kind == "opencode").count();
    let busy = rows.iter().filter(|r| r.busy).count();
    let children = rows.iter().filter(|r| r.child).count();
    format!(
        "Чатів {} · Працює {}\nCodex · {}\nOpenCode · {}{}",
        rows.len(),
        busy,
        codex,
        oc,
        if children > 0 {
            format!("  (з них підчатів {children})")
        } else {
            String::new()
        }
    )
}

fn scope_json(s: &Scope) -> Value {
    json!({"limit": s.limit, "provider": s.provider, "active_only": s.active, "inactive_only": s.inactive,
        "intent": s.intent, "page": s.page, "children_only": s.children})
}
fn item_json(it: &Item) -> Value {
    let resolved = it.later.is_some();
    let mut m = Map::new();
    m.insert("kind".into(), json!(it.chat.kind));
    m.insert("id".into(), json!(it.chat.id));
    if it.chat.account != Account::A {
        m.insert("account".into(), json!(it.chat.account.label()));
    }
    m.insert("title".into(), json!(it.chat.title));
    m.insert("model".into(), json!(it.chat.model));
    m.insert(
        "state".into(),
        json!(if resolved {
            "resolved"
        } else {
            it.state.as_str()
        }),
    );
    m.insert("original".into(), json!(it.state));
    m.insert("active".into(), json!(it.chat.busy));
    m.insert("child".into(), json!(it.chat.child));
    m.insert("updated".into(), json!(it.chat.updated));
    m.insert("answered_at".into(), json!(it.answered_at));
    m.insert("has_answer".into(), json!(it.answer.is_some()));
    if let Some(p) = &it.later {
        m.insert(
            "later_result".into(),
            json!({"by": p.by, "answered_at": fmt_time(p.time), "at": p.time, "result": p.result}),
        );
    }
    Value::Object(m)
}
#[allow(clippy::too_many_arguments)]
fn build_report(
    mode: &str,
    intent: &str,
    page: usize,
    pages: usize,
    total: usize,
    page_size: usize,
    order: &[Chat],
    items: &[Item],
    scope: Option<&Scope>,
    action: Option<&str>,
) -> Value {
    let mut m = Map::new();
    m.insert("mode".into(), json!(mode));
    m.insert("intent".into(), json!(intent));
    m.insert("page".into(), json!(page));
    m.insert("pages".into(), json!(pages));
    m.insert("total".into(), json!(total));
    m.insert("page_size".into(), json!(page_size));
    m.insert("order".into(), json!(pairs_json(order)));
    m.insert("scope".into(), scope.map(scope_json).unwrap_or(Value::Null));
    if let Some(a) = action {
        m.insert("action".into(), json!(a));
    }
    m.insert(
        "items".into(),
        Value::Array(items.iter().map(item_json).collect()),
    );
    Value::Object(m)
}
fn with_page(rep: &Value, page: usize, pages: usize, total: usize, items: &[Item]) -> Value {
    let mut m = rep.as_object().cloned().unwrap_or_default();
    m.insert("page".into(), json!(page));
    m.insert("pages".into(), json!(pages));
    m.insert("total".into(), json!(total));
    m.insert(
        "items".into(),
        Value::Array(items.iter().map(item_json).collect()),
    );
    Value::Object(m)
}

fn listing_line(it: &Item) -> String {
    let mut s = format!(
        "{} · {} · {}",
        source_name(&it.chat.kind),
        label_chat(&it.state),
        title(&it.chat)
    );
    if let Some(p) = &it.later {
        s.push_str(&format!(" → можливо, доробив {}", p.by));
    }
    s
}
fn listing_answer(items: &[Item]) -> String {
    items
        .iter()
        .map(listing_line)
        .collect::<Vec<_>>()
        .join("\n")
}
fn running_count(items: &[Item]) -> usize {
    items.iter().filter(|i| i.state == "running").count()
}
fn review_digest(items: &[Item], question: &str, _work: bool) -> String {
    let n = items.len();
    let q = norm(question);
    let asking = providers(&q).len() == 2 && R_HANDOFF.is_match(&q);
    let mut closed: Vec<&Item> = items.iter().filter(|i| i.later.is_some()).collect();
    if asking && let Some(dir) = direction(&q) {
        closed.retain(|i| i.chat.kind != dir);
    }
    let mut lines = Vec::new();
    for it in closed.iter().take(3) {
        let p = it.later.as_ref().unwrap();
        lines.push(format!(
            "Можливо дороблено · {} → {} · {} · {}",
            title(&it.chat),
            p.by,
            fmt_time(p.time),
            p.result
        ));
    }
    if closed.len() > 3 {
        lines.push(format!("Ще збігів · {}", closed.len() - 3));
    }
    if asking {
        return if lines.is_empty() {
            "Не знайшов підтвердження, що інший агент доробив завдання.".into()
        } else {
            lines.join("\n")
        };
    }
    let answered = items.iter().filter(|i| i.state == "answered").count();
    if answered > 0 {
        lines.insert(0, format!("Відповіли · {answered} із {n}"));
    }
    for state in ["failed", "interrupted"] {
        let found: Vec<&Item> = items
            .iter()
            .filter(|i| i.state == state && i.later.is_none())
            .collect();
        if !found.is_empty() {
            let suffix = if found.len() > 1 {
                format!(" (+{})", found.len() - 1)
            } else {
                String::new()
            };
            lines.push(format!(
                "{} · {}{}",
                label_chat(state),
                title(&found[0].chat),
                suffix
            ));
        }
    }
    let unknown = items
        .iter()
        .filter(|i| i.state == "unknown" && i.later.is_none())
        .count();
    if unknown > 0 {
        lines.push(format!("Невідомий статус · {unknown}"));
    }
    if !items.is_empty() && items.iter().all(|i| i.state == "running") {
        let mut s = format!(
            "Працюють · {}",
            items
                .iter()
                .take(3)
                .map(|i| title(&i.chat))
                .collect::<Vec<_>>()
                .join(", ")
        );
        if items.len() > 3 {
            s.push_str(&format!(" (+{})", items.len() - 3));
        }
        lines.push(s);
    }
    let missing = items
        .iter()
        .filter(|i| i.state == "answered" && i.later.is_none() && i.answer.is_none())
        .count();
    if missing > 0 {
        lines.push(format!("Без витягу · {missing}"));
    }
    let answers: Vec<&Item> = items
        .iter()
        .filter(|i| i.later.is_none() && i.answer.is_some())
        .collect();
    if !answers.is_empty() {
        lines.push("Останні завдання".into());
        for it in answers.iter().take(5) {
            lines.push(format!(
                "{} — {}",
                title(&it.chat),
                it.answer.as_ref().unwrap()
            ));
        }
    }
    if lines.is_empty() {
        lines.push("Немає витягів для оцінки.".into());
    }
    lines.join("\n")
}
fn summary(items: &[Item]) -> String {
    let n = items.len();
    let resolved = items.iter().filter(|i| i.later.is_some()).count();
    let answers = items
        .iter()
        .filter(|i| i.state == "answered" && i.later.is_none())
        .count();
    let responded = answers
        + items
            .iter()
            .filter(|i| i.state == "answered" && i.later.is_some())
            .count();
    let mut lines = vec![format!("Відповіли · {responded} із {n}")];
    for key in ["interrupted", "failed", "running", "unknown"] {
        let count = items
            .iter()
            .filter(|i| i.later.is_none() && i.state == key)
            .count();
        if count > 0 {
            lines.push(format!("{} · {}", label_follow(key), count));
        }
    }
    if resolved > 0 {
        lines.push(format!("Можливо, доробив інший агент · {resolved}"));
    }
    if answers > 0 {
        lines.push(format!("Без підтвердження завершення · {answers}"));
    } else if resolved != n {
        lines.push("Завершення всіх завдань не підтверджено.".into());
    }
    lines.join("\n")
}

struct Parts {
    a: String,
    source: String,
    group: Vec<Chat>,
    report: Value,
}
fn entry(q: &str, at: i64, p: Parts) -> Value {
    json!({"q": q, "a": p.a, "at": at, "catalog": true, "source": p.source,
        "group": pairs_json(&p.group), "report": p.report})
}
fn empty_parts(scope: Option<&Scope>, mode: &str) -> Parts {
    let intent = scope.map(|s| s.intent).unwrap_or("review");
    Parts {
        a: "Чатів за цим запитом немає.".into(),
        source: "Чатів 0 · Працює 0".into(),
        group: Vec::new(),
        report: build_report(mode, intent, 1, 0, 0, 8, &[], &[], scope, None),
    }
}
fn named_title(q: &str) -> Option<String> {
    R_NAMED
        .captures(q)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
}
fn followup_empty(rep: &Value, action: &str) -> Parts {
    Parts {
        a: "У цій перевірці таких чатів немає.".into(),
        source: "Чатів 0 · Працює 0".into(),
        group: Vec::new(),
        report: build_report(
            "followup",
            rep.get("intent")
                .and_then(Value::as_str)
                .unwrap_or("review"),
            1,
            0,
            0,
            5,
            &[],
            &[],
            None,
            Some(action),
        ),
    }
}
fn nav_page(rep: &Value, page: usize, rows: &[Chat], cancel: &AtomicBool) -> Result<Parts> {
    let mode = rep.get("mode").and_then(Value::as_str).unwrap_or("");
    let order = pairs_from_value(rep.get("order").unwrap_or(&Value::Null));
    let pages = rep.get("pages").and_then(Value::as_u64).unwrap_or(0) as usize;
    let size = rep
        .get("page_size")
        .and_then(Value::as_u64)
        .unwrap_or(if mode == "followup" { 5 } else { 8 }) as usize;
    let total = order.len();
    if mode == "list" {
        if page > pages {
            let report = with_page(rep, page, pages, total, &[]);
            return Ok(Parts {
                a: format!("Є сторінки від 1 до {pages}."),
                source: "Каталог CCX".into(),
                group: Vec::new(),
                report,
            });
        }
        let start = page.saturating_sub(1).saturating_mul(size).min(total);
        let end = start.saturating_add(size).min(total);
        let chats = chats_from_pairs(&order[start.min(total)..end], rows, Some(rep));
        let items = analyze(&chats, rows, cancel)?;
        let mut a = listing_answer(&items);
        let source = format!("Чатів {total} · {page}/{pages}");
        if page < pages {
            a.push_str("\n\nНаступна сторінка · «далі»");
        }
        let report = with_page(rep, page, pages, total, &items);
        return Ok(Parts {
            a,
            source,
            group: chats,
            report,
        });
    }
    if pages == 0 || order.is_empty() {
        return Ok(followup_empty(
            rep,
            rep.get("action").and_then(Value::as_str).unwrap_or("all"),
        ));
    }
    let p = page.clamp(1, pages);
    let start = (p - 1).saturating_mul(size).min(total);
    let end = start.saturating_add(size).min(total);
    let chats = chats_from_pairs(&order[start..end], rows, Some(rep));
    let items = analyze(&chats, rows, cancel)?;
    let action = rep.get("action").and_then(Value::as_str).unwrap_or("all");
    let mut lines = followup_lines(&items, action);
    if pages > 1 {
        lines.push(format!(
            "Сторінка {p}/{pages} · «{}»",
            if p < pages { "далі" } else { "назад" }
        ));
    }
    let running = chats.iter().filter(|c| c.busy).count();
    let report = with_page(rep, p, pages, total, &items);
    Ok(Parts {
        a: lines.join("\n"),
        source: format!("Чатів {total} · Працює {running}"),
        group: chats,
        report,
    })
}
fn chats_from_pairs(pairs: &[ChatKey], rows: &[Chat], rep: Option<&Value>) -> Vec<Chat> {
    let map: HashMap<ChatKey, &Chat> = rows.iter().map(|c| (key(c), c)).collect();
    pairs
        .iter()
        .filter_map(|k| {
            if let Some(c) = map.get(k) {
                return Some((*c).clone());
            }
            let items = rep?.get("items")?.as_array()?;
            let it = items.iter().find(|v| {
                v.get("kind").and_then(Value::as_str) == Some(k.0.as_str())
                    && v.get("id").and_then(Value::as_str) == Some(k.1.as_str())
                    && account_from_str(v.get("account").and_then(Value::as_str)) == k.2
            })?;
            Some(Chat {
                kind: k.0.clone(),
                id: k.1.clone(),
                title: it.get("title").and_then(Value::as_str).unwrap_or("").into(),
                detail: String::new(),
                model: it.get("model").and_then(Value::as_str).unwrap_or("").into(),
                extra: String::new(),
                updated: it.get("updated").and_then(Value::as_i64).unwrap_or(0),
                busy: it.get("active").and_then(Value::as_bool).unwrap_or(false),
                child: it.get("child").and_then(Value::as_bool).unwrap_or(false),
                opened: false,
                parent: String::new(),
                account: k.2,
            })
        })
        .collect()
}

fn followup_action(q: &str, fresh_is_none: bool) -> Option<&'static str> {
    if R_REFRESH.is_match(q) {
        return Some("refresh");
    }
    let reference = R_REF.is_match(q);
    if !reference {
        if R_UNCONFIRMED.is_match(q) {
            return Some("unconfirmed");
        }
        if !q.contains("не") && R_DONE_ASK.is_match(q) {
            return Some("done");
        }
        if R_ISSUES_WORD.is_match(q) {
            if (q.contains("помил") || q.contains("збо") || q.contains("впав"))
                && !q.contains("перерва")
            {
                return Some("failed");
            }
            if q.contains("перерва") && !q.contains("помил") {
                return Some("interrupted");
            }
            return Some("issues");
        }
        if R_RESOLVED_WORD.is_match(q) {
            return Some("resolved");
        }
        if R_NEEDS_WORD.is_match(q) {
            return Some("issues");
        }
        if R_REST_FULL.is_match(q) {
            return Some("answered");
        }
        if !fresh_is_none {
            return None;
        }
        if R_SUMMARY_FULL.is_match(q) {
            return Some("summary");
        }
        return None;
    }
    if R_REST_FULL.is_match(q) {
        return Some("answered");
    }
    if R_INACTIVE.is_match(q) {
        return Some("idle");
    }
    if R_NO_REPLY_REF.is_match(q) {
        return Some("no_reply");
    }
    if R_ISSUES_WORD.is_match(q) {
        if (q.contains("помил") || q.contains("збо") || q.contains("впав"))
            && !q.contains("перерва")
        {
            return Some("failed");
        }
        if q.contains("перерва") && !q.contains("помил") {
            return Some("interrupted");
        }
        return Some("issues");
    }
    if R_RESOLVED_WORD.is_match(q) {
        return Some("resolved");
    }
    if R_NEEDS_WORD.is_match(q) {
        return Some("issues");
    }
    if R_ACTIVE.is_match(q) && !q.contains("не прац") {
        return Some("running");
    }
    if R_DONE_REF.is_match(q) && !q.contains("не ") {
        return Some("done");
    }
    if R_ALLOWED_REF.is_match(q) || (fresh_is_none && R_SUMMARY_FULL.is_match(q)) {
        return Some("summary");
    }
    None
}
fn keep(it: &Item, action: &str) -> bool {
    let resolved = it.later.is_some();
    let st = it.state.as_str();
    match action {
        "all" => true,
        "running" => it.chat.busy,
        "idle" => !it.chat.busy,
        "no_reply" => st != "answered",
        "unconfirmed" => st == "answered" && !resolved,
        "issues" => !resolved && matches!(st, "failed" | "interrupted" | "unknown"),
        "failed" => !resolved && st == "failed",
        "interrupted" => !resolved && st == "interrupted",
        "resolved" => resolved,
        "answered" => !resolved && st == "answered",
        _ => true,
    }
}
fn followup_lines(items: &[Item], action: &str) -> Vec<String> {
    items
        .iter()
        .map(|it| {
            let resolved = it.later.is_some();
            let dstate = if resolved {
                "resolved"
            } else {
                it.state.as_str()
            };
            let label = match action {
                "unconfirmed" => "Без підтвердження",
                "idle" => "Не працює",
                _ => label_follow(dstate),
            };
            let detail = it
                .later
                .as_ref()
                .map(|p| format!(" — {}", p.by))
                .unwrap_or_default();
            format!("{label} · {}{}", title(&it.chat), detail)
        })
        .collect()
}
fn do_followup(rep: &Value, action: &str, rows: &[Chat], cancel: &AtomicBool) -> Result<Parts> {
    let base_pairs = pairs_from_value(
        rep.get("order")
            .or_else(|| rep.get("group"))
            .unwrap_or(&Value::Null),
    );
    let base = chats_from_pairs(&base_pairs, rows, Some(rep));
    if base.is_empty() {
        return Ok(followup_empty(rep, action));
    }
    let items = analyze(&base, rows, cancel)?;
    if action == "refresh" {
        let a = review_digest(&items, "", false);
        let source = format!("Чатів {} · Працює {}", items.len(), running_count(&items));
        let report = build_report(
            "followup",
            "review",
            1,
            1,
            items.len(),
            items.len().max(1),
            &base,
            &items,
            None,
            Some(action),
        );
        return Ok(Parts {
            a,
            source,
            group: base,
            report,
        });
    }
    if matches!(action, "summary" | "done") {
        let a = summary(&items);
        let source = format!("Чатів {} · Працює {}", items.len(), running_count(&items));
        let report = build_report(
            "followup",
            "review",
            1,
            1,
            items.len(),
            items.len().max(1),
            &base,
            &items,
            None,
            Some(action),
        );
        return Ok(Parts {
            a,
            source,
            group: base,
            report,
        });
    }
    let filtered: Vec<Item> = items.into_iter().filter(|it| keep(it, action)).collect();
    if filtered.is_empty() {
        return Ok(followup_empty(rep, action));
    }
    let pages = filtered.len().div_ceil(5);
    let page = 1;
    let slice = &filtered[..5.min(filtered.len())];
    let mut lines = followup_lines(slice, action);
    if pages > 1 {
        lines.push(format!("Сторінка {page}/{pages} · «далі»"));
    }
    let order: Vec<Chat> = filtered.iter().map(|i| i.chat.clone()).collect();
    let group: Vec<Chat> = slice.iter().map(|i| i.chat.clone()).collect();
    let running = order.iter().filter(|c| c.busy).count();
    let report = build_report(
        "followup",
        "review",
        page,
        pages,
        filtered.len(),
        5,
        &order,
        slice,
        None,
        Some(action),
    );
    Ok(Parts {
        a: lines.join("\n"),
        source: format!("Чатів {} · Працює {running}", filtered.len()),
        group,
        report,
    })
}

fn history(vault: &Value) -> Vec<Value> {
    let v = vault
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| vault.clone());
    if let Some(a) = v.as_array() {
        return a.clone();
    }
    if v.get("report").is_some() && (v.get("q").is_some() || v.get("a").is_some()) {
        return vec![v];
    }
    for key in ["history", "entries", "turns", "messages", "review"] {
        if let Some(a) = v.get(key).and_then(Value::as_array) {
            return a.clone();
        }
    }
    for ptr in ["/vault/history", "/chat/history"] {
        if let Some(a) = v.pointer(ptr).and_then(Value::as_array) {
            return a.clone();
        }
    }
    Vec::new()
}
fn wanted_page(q: &str, rep: &Value) -> Option<usize> {
    let mode = rep.get("mode").and_then(Value::as_str)?;
    if !matches!(mode, "list" | "followup") {
        return None;
    }
    let pages = rep.get("pages").and_then(Value::as_u64)? as usize;
    if pages <= 1 {
        return None;
    }
    let page = rep.get("page").and_then(Value::as_u64).unwrap_or(1) as usize;
    if let Some(c) = R_NAV_PAGE.captures(q) {
        return Some(c.get(1)?.as_str().parse::<usize>().ok()?.max(1));
    }
    match q {
        "далі"
        | "ще"
        | "покажи решту"
        | "наступна"
        | "наступну"
        | "наступна сторінка"
        | "наступну сторінку"
        | "next" => Some(page.saturating_add(1)),
        "назад"
        | "попередня"
        | "попередню"
        | "попередня сторінка"
        | "попередню сторінку"
        | "back" => Some(page.saturating_sub(1).max(1)),
        _ => None,
    }
}

pub fn respond(question: &str, rows: &[Chat], vault: &Value, cancel: &AtomicBool) -> Result<Value> {
    stop(cancel)?;
    let at = now();
    let qn = norm(question);
    let mut sorted = rows.to_vec();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.updated));
    let hist = history(vault);
    if let Some(last) = hist
        .last()
        .and_then(|v| v.get("report"))
        .filter(|r| r.is_object())
        && let Some(page) = wanted_page(&qn, last)
    {
        let p = nav_page(last, page, &sorted, cancel)?;
        return Ok(entry(question, at, p));
    }
    let scope = overview(&qn);
    if let Some(last) = hist
        .last()
        .and_then(|v| v.get("report"))
        .filter(|r| r.is_object())
        && let Some(action) = followup_action(&qn, scope.is_none())
    {
        let p = do_followup(last, action, &sorted, cancel)?;
        return Ok(entry(question, at, p));
    }
    let Some(s) = scope else {
        if let Some(title) = named_title(&qn) {
            let selected: Vec<Chat> = sorted
                .iter()
                .filter(|r| r.title.trim().to_lowercase() == title)
                .take(1)
                .cloned()
                .collect();
            if selected.is_empty() {
                return Ok(entry(question, at, empty_parts(None, "empty")));
            }
            let items = analyze(&selected, &sorted, cancel)?;
            let a = if items.len() == 1 {
                listing_line(&items[0])
            } else {
                review_digest(&items, question, false)
            };
            let source = format!("Чатів {} · Працює {}", items.len(), running_count(&items));
            let report = build_report(
                "review",
                "review",
                1,
                1,
                items.len(),
                8,
                &selected,
                &items,
                None,
                None,
            );
            return Ok(entry(
                question,
                at,
                Parts {
                    a,
                    source,
                    group: selected,
                    report,
                },
            ));
        }
        return Ok(entry(question, at, empty_parts(None, "empty")));
    };
    let base = batch_rows(&sorted, &s);
    if s.intent == "count" {
        let a = format!("{}\n\nНазви · «{}»", inventory(&base), list_command(&s));
        let report = build_report(
            "count",
            "count",
            1,
            1,
            base.len(),
            base.len(),
            &base,
            &[],
            Some(&s),
            None,
        );
        return Ok(entry(
            question,
            at,
            Parts {
                a,
                source: "Каталог CCX".into(),
                group: base,
                report,
            },
        ));
    }
    if base.is_empty() {
        return Ok(entry(
            question,
            at,
            empty_parts(Some(&s), if s.intent == "list" { "list" } else { "review" }),
        ));
    }
    let selected;
    let order;
    let mut page = 1;
    let mut pages = 1;
    let mut mode = if s.intent == "work" { "work" } else { "review" };
    if s.intent == "list" {
        let total = base.len();
        pages = total.div_ceil(8);
        page = s.page.max(1);
        if (page - 1) * 8 >= total {
            let report = build_report(
                "list",
                "list",
                page,
                pages,
                total,
                8,
                &base,
                &[],
                Some(&s),
                None,
            );
            return Ok(entry(
                question,
                at,
                Parts {
                    a: format!("Є сторінки від 1 до {pages}."),
                    source: "Каталог CCX".into(),
                    group: Vec::new(),
                    report,
                },
            ));
        }
        let start = (page - 1) * 8;
        selected = base[start..(start + 8).min(total)].to_vec();
        order = base;
        mode = "list";
    } else {
        selected = base.clone();
        order = base;
    }
    let items = analyze(&selected, &sorted, cancel)?;
    let (a, source) = if mode == "list" {
        let mut a = listing_answer(&items);
        let total = order.len();
        if page < pages {
            a.push_str("\n\nНаступна сторінка · «далі»");
        }
        (a, format!("Чатів {total} · {page}/{pages}"))
    } else {
        let work = s.intent == "work";
        let single = items.len() == 1
            && !work
            && !R_RESUME.is_match(&qn)
            && !R_HANDOFF.is_match(&qn)
            && !R_CHECK.is_match(&qn)
            && !R_ISSUES.is_match(&qn);
        let a = if single {
            listing_line(&items[0])
        } else {
            review_digest(&items, question, work)
        };
        (
            a,
            format!("Чатів {} · Працює {}", items.len(), running_count(&items)),
        )
    };
    let report = build_report(
        mode,
        s.intent,
        page,
        pages,
        order.len(),
        8,
        &order,
        &items,
        Some(&s),
        None,
    );
    Ok(entry(
        question,
        at,
        Parts {
            a,
            source,
            group: selected,
            report,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows() -> Vec<Chat> {
        (1..=45)
            .map(|i| Chat {
                kind: if i % 2 == 0 { "codex" } else { "opencode" }.into(),
                id: format!("mock-record-{i}"),
                title: format!("Item {i}"),
                updated: i,
                busy: i > 40,
                ..Default::default()
            })
            .collect()
    }
    #[test]
    fn list_paging_keeps_original_order() {
        let mut rows = rows();
        let cancel = AtomicBool::new(false);
        let first = respond("Список останніх 20 чатів", &rows, &Value::Null, &cancel).unwrap();
        assert_eq!(first["report"]["total"], 20);
        assert_eq!(first["group"][0][1], "mock-record-45");
        rows[0].updated = 99;
        let next = respond("далі", &rows, &json!({"history":[first]}), &cancel).unwrap();
        assert_eq!(next["report"]["page"], 2);
        assert_eq!(next["group"][0][1], "mock-record-37");
        assert!(next.get("agent").is_none());
    }
    #[test]
    fn inactive_review_and_followup_use_same_scope() {
        let rows = rows();
        let cancel = AtomicBool::new(false);
        let a = respond(
            "Перевір останні 30 неактивних агентів",
            &rows,
            &Value::Null,
            &cancel,
        )
        .unwrap();
        assert_eq!(a["report"]["total"], 30);
        assert_eq!(a["group"][0][1], "mock-record-40");
        let b = respond("Онови", &rows, &json!({"history":[a.clone()]}), &cancel).unwrap();
        assert_eq!(b["group"], a["group"]);
        let c = respond(
            "Усі інші 30 завершені?",
            &rows,
            &json!({"history":[a.clone()]}),
            &cancel,
        )
        .unwrap();
        assert_eq!(c["report"]["total"], 30);
        assert_eq!(c["group"], a["group"]);
        assert!(respond("Список чатів", &rows, &Value::Null, &AtomicBool::new(true)).is_err());
    }
    #[test]
    fn report_keys_and_pairs_separate_accounts_and_keep_a_shape() {
        let a = Chat {
            kind: "codex".into(),
            id: "same".into(),
            title: "A".into(),
            updated: 1,
            ..Default::default()
        };
        let b = Chat {
            kind: "codex".into(),
            id: "same".into(),
            title: "B".into(),
            updated: 2,
            account: Account::B,
            ..Default::default()
        };
        assert_ne!(key(&a), key(&b));
        let pairs = pairs_json(&[a.clone(), b.clone()]);
        assert_eq!(pairs[0], json!(["codex", "same"]));
        assert_eq!(pairs[1], json!(["codex", "same", "B"]));
        let decoded = pairs_from_value(&Value::Array(pairs));
        assert_eq!(decoded, vec![key(&a), key(&b)]);
        assert_eq!(pairs_from_value(&json!([["codex", "same"]])), vec![key(&a)]);
        let got = chats_from_pairs(&decoded, &[a.clone(), b.clone()], None);
        assert_eq!(got, vec![a.clone(), b.clone()]);

        let item = |chat: &Chat| Item {
            chat: chat.clone(),
            state: "answered".into(),
            answer: None,
            answered_at: None,
            later: None,
        };
        let a_item = item_json(&item(&a));
        let b_item = item_json(&item(&b));
        assert!(a_item.get("account").is_none());
        assert_eq!(b_item["account"], "B");
        let rep = json!({"items": [a_item, b_item]});
        let fallback = chats_from_pairs(&decoded, &[], Some(&rep));
        assert_eq!(fallback, vec![a, b]);
    }
    fn test_codex_db(path: &Path, sql: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        Connection::open(path).unwrap().execute_batch(sql).unwrap();
    }
    #[test]
    fn report_dbs_route_codex_by_account_and_fail_closed_without_b() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a_path = root.join("a-history.sqlite");
        let b_path = root.join("b-history.sqlite");
        let op = root.join("opencode.db");
        test_codex_db(
            &a_path,
            r#"
            CREATE TABLE thread_turns (
                thread_id TEXT, rollout_ordinal INTEGER, status TEXT, completed_at INTEGER,
                turn_id TEXT, final_agent_item_id TEXT
            );
            CREATE TABLE thread_items (
                thread_id TEXT, turn_id TEXT, item_id TEXT, item_type TEXT, item_json TEXT
            );
            INSERT INTO thread_turns VALUES ('same', 1, 'completed', 1000, 't-a', 'i-a');
            INSERT INTO thread_items VALUES ('same', 't-a', 'i-a', 'agentMessage',
                '{"text":"answer A","phase":"final_answer"}');
            "#,
        );
        test_codex_db(
            &b_path,
            r#"
            CREATE TABLE thread_turns (
                thread_id TEXT, rollout_ordinal INTEGER, status TEXT, completed_at INTEGER,
                turn_id TEXT, final_agent_item_id TEXT
            );
            CREATE TABLE thread_items (
                thread_id TEXT, turn_id TEXT, item_id TEXT, item_type TEXT, item_json TEXT
            );
            INSERT INTO thread_turns VALUES ('same', 1, 'interrupted', 2000, 't-b', 'i-b');
            INSERT INTO thread_turns VALUES ('b-answer', 1, 'completed', 2000, 't-b2', 'i-b2');
            INSERT INTO thread_items VALUES ('b-answer', 't-b2', 'i-b2', 'agentMessage',
                '{"text":"answer B","phase":"final_answer"}');
            "#,
        );
        let dbs = Dbs::open_at(&a_path, Some(&b_path), &op);
        let a = Chat {
            kind: "codex".into(),
            id: "same".into(),
            ..Default::default()
        };
        let b = Chat {
            kind: "codex".into(),
            id: "same".into(),
            account: Account::B,
            ..Default::default()
        };
        assert_eq!(dbs.outcome(&a), ("answered".into(), Some(1000)));
        assert_eq!(dbs.outcome(&b), ("interrupted".into(), Some(2000)));
        assert_eq!(dbs.records(&a, 3), vec![(1000, "answer A".into())]);
        assert!(dbs.records(&b, 3).is_empty());
        let b_answer = Chat {
            kind: "codex".into(),
            id: "b-answer".into(),
            account: Account::B,
            ..Default::default()
        };
        assert_eq!(dbs.outcome(&b_answer), ("answered".into(), Some(2000)));
        assert_eq!(dbs.records(&b_answer, 3), vec![(2000, "answer B".into())]);

        let missing_b = root.join("missing-b.sqlite");
        let no_b = Dbs::open_at(&a_path, None, &op);
        assert_eq!(no_b.outcome(&b), ("unknown".into(), None));
        assert!(no_b.records(&b, 3).is_empty());
        assert_eq!(no_b.outcome(&a), ("answered".into(), Some(1000)));
        let absent_b = Dbs::open_at(&a_path, Some(&missing_b), &op);
        assert_eq!(absent_b.outcome(&b), ("unknown".into(), None));
        assert!(absent_b.records(&b, 3).is_empty());
        assert!(!missing_b.exists());
        assert!(!op.exists());
    }
}
