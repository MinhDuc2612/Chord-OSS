//! Find what fits the task: which tools to show the model, and which skill.
//!
//! A model that gets 90 tool descriptions in each request is slow and makes
//! more mistakes. So it gets a small set, and `tool_search` to load more.

use crate::embedding::{cosine_similarity, EmbeddingDriver};
use openfang_types::tool::ToolDefinition;
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// With this many tools or fewer, the model gets all of them.
const SHOW_ALL: usize = 24;

/// Always shown.
const CORE: &[&str] = &[
    "file_read",
    "file_write",
    "file_list",
    "apply_patch",
    "shell_exec",
    "web_search",
    "web_fetch",
    "browser_navigate",
    "browser_read_page",
    "memory_store",
    "memory_recall",
    "skill_list",
    "skill_describe",
    "script_run",
];

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "you", "your", "are", "can", "use",
    "please", "what", "how", "all", "any", "not", "but", "have", "has", "was", "will", "into",
    "then", "when", "them", "they", "its", "about", "want", "need", "make", "tool", "tools", "get",
    "one", "out", "our",
];

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

/// "email" and "emails" are the same word, "schedule" and "scheduled" too.
fn alike(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) >= 4 && (a.starts_with(b) || b.starts_with(a)))
}

/// Words of the question that are in the name (3 points) or description (1).
fn score(query: &BTreeSet<String>, name: &str, description: &str) -> usize {
    let (name, description) = (words(name), words(description));
    query
        .iter()
        .map(|q| {
            if name.iter().any(|w| alike(q, w)) {
                3
            } else {
                usize::from(description.iter().any(|w| alike(q, w)))
            }
        })
        .sum()
}

/// Tools of this app that work together: `browser_click` needs `browser_type`.
fn family(name: &str) -> Option<&str> {
    let first = name.split('_').next()?;
    (first != "mcp" && name.len() > first.len()).then_some(first)
}

/// The best tools for this text, with the tools that belong to them.
pub(crate) fn find_tools(tools: &[ToolDefinition], text: &str, most: usize) -> Vec<String> {
    let query = words(text);
    let mut hits: Vec<(usize, &str)> = tools
        .iter()
        .map(|t| (score(&query, &t.name, &t.description), t.name.as_str()))
        .filter(|(s, _)| *s >= 2)
        .collect();
    hits.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    hits.truncate(most);
    let families: BTreeSet<&str> = hits
        .iter()
        .filter(|(s, _)| *s >= 3)
        .filter_map(|(_, n)| family(n))
        .collect();
    tools
        .iter()
        .map(|t| t.name.as_str())
        .filter(|n| {
            hits.iter().any(|(_, h)| h == n) || family(n).is_some_and(|f| families.contains(f))
        })
        .map(str::to_string)
        .collect()
}

pub(crate) const TOOL_SEARCH: &str = "tool_search";

/// The tools to send with a request. `open` = found or used in this task.
pub(crate) fn show(tools: &[ToolDefinition], open: &BTreeSet<String>) -> Vec<ToolDefinition> {
    if tools.len() <= SHOW_ALL {
        return tools.to_vec();
    }
    let mut out: Vec<ToolDefinition> = tools
        .iter()
        .filter(|t| CORE.contains(&t.name.as_str()) || open.contains(&t.name))
        .cloned()
        .collect();
    out.push(ToolDefinition {
        name: TOOL_SEARCH.into(),
        description: "Only some of your tools are loaded now. Find and load others by what they do, for example \"send email\" or \"schedule a task\". You can use them in your next step.".into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": { "query": { "type": "string", "description": "What you want to do, in English" } },
            "required": ["query"]
        }),
    });
    out
}

// ---------------------------------------------------------------------------
// Skills
// ---------------------------------------------------------------------------

/// How often a skill worked.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SkillCount {
    pub worked: u32,
    pub failed: u32,
    /// What went wrong the last time.
    pub problem: String,
}

impl SkillCount {
    /// 1 for a skill that never failed, near 0 for one that always fails.
    fn trust(&self) -> f32 {
        (self.worked + 2) as f32 / (self.worked + self.failed + 2) as f32
    }

    /// What the model reads next to the skill.
    pub(crate) fn note(&self) -> Option<String> {
        if self.worked + self.failed == 0 {
            return None;
        }
        let mut out = format!(
            "This skill worked {} time(s) and failed {} time(s).",
            self.worked, self.failed
        );
        if !self.problem.is_empty() {
            out.push_str(&format!(
                " The last problem: {}\nIf you find a better way, save it with skill_save under the same name.",
                self.problem
            ));
        }
        Some(out)
    }
}

/// Meaning of texts that were read before. Descriptions do not change often.
static MEANING: Mutex<Option<HashMap<String, Vec<f32>>>> = Mutex::new(None);
/// The embedding model did not answer: use words only until this time.
static WAIT: Mutex<Option<Instant>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Embeddings for all texts, from the cache where possible.
async fn meaning(
    driver: &(dyn EmbeddingDriver + Send + Sync),
    texts: &[&str],
) -> Option<Vec<Vec<f32>>> {
    if lock(&WAIT).is_some_and(|t| t > Instant::now()) {
        return None;
    }
    let key = |t: &str| format!("{}:{t}", driver.dimensions());
    let missing: Vec<&str> = {
        let mut cache = lock(&MEANING);
        let cache = cache.get_or_insert_with(HashMap::new);
        // ponytail: when full, start again. An LRU if there are ever 2000 skills.
        if cache.len() > 2000 {
            cache.clear();
        }
        texts
            .iter()
            .copied()
            .filter(|t| !cache.contains_key(&key(t)))
            .collect()
    };
    if !missing.is_empty() {
        let answer = tokio::time::timeout(Duration::from_secs(8), driver.embed(&missing)).await;
        match answer {
            Ok(Ok(found)) if found.len() == missing.len() => {
                let mut cache = lock(&MEANING);
                let cache = cache.get_or_insert_with(HashMap::new);
                for (text, v) in missing.iter().zip(found) {
                    cache.insert(key(text), v);
                }
            }
            _ => {
                *lock(&WAIT) = Some(Instant::now() + Duration::from_secs(600));
                return None;
            }
        }
    }
    let cache = lock(&MEANING);
    let cache = cache.as_ref()?;
    texts.iter().map(|t| cache.get(&key(t)).cloned()).collect()
}

/// Skills that fit the text, best first. By meaning if there is an embedding
/// model, and by words. A skill that often fails goes down.
pub(crate) async fn find_skills(
    text: &str,
    skills: &[(String, String, SkillCount)],
    embed: Option<&(dyn EmbeddingDriver + Send + Sync)>,
) -> Vec<String> {
    let query = words(text);
    let near = match embed {
        Some(driver) if !skills.is_empty() && !text.trim().is_empty() => {
            let about: Vec<String> = skills.iter().map(|(n, d, _)| format!("{n}: {d}")).collect();
            let mut texts = vec![openfang_types::truncate_str(text, 1000)];
            texts.extend(about.iter().map(String::as_str));
            meaning(driver, &texts).await
        }
        _ => None,
    };
    let mut ranked: Vec<(f32, &str)> = skills
        .iter()
        .enumerate()
        .filter_map(|(i, (name, description, count))| {
            let by_words = score(&query, name, description).min(6) as f32 / 6.0;
            let by_meaning = near
                .as_ref()
                .map(|v| cosine_similarity(&v[0], &v[i + 1]))
                .unwrap_or(0.0);
            // ponytail: 0.45 fits common embedding models. Tune it if yours
            // gives high or low numbers for everything.
            let fits = by_words >= 0.3 || by_meaning >= 0.45;
            fits.then_some(((by_words * 0.4 + by_meaning) * count.trust(), name.as_str()))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked.iter().map(|(_, n)| n.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> ToolDefinition {
        ToolDefinition {
            name: name.into(),
            description: description.into(),
            input_schema: serde_json::json!({}),
        }
    }

    #[test]
    fn shows_only_the_tools_that_fit() {
        let all = crate::tool_runner::builtin_tool_definitions();
        let names = |v: &[ToolDefinition]| v.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let open = |text: &str| find_tools(&all, text, 12).into_iter().collect();

        let few = show(&all, &open("say hello"));
        assert!(few.len() < all.len() / 2, "{} of {}", few.len(), all.len());
        assert!(names(&few).contains(&TOOL_SEARCH.to_string()));
        assert!(!names(&few).contains(&"cron_create".to_string()));

        // One hit brings the tools that belong to it.
        let web = names(&show(&all, &open("log in with the browser, fill the form")));
        for t in ["browser_click", "browser_type"] {
            assert!(web.contains(&t.to_string()), "{t} not in {web:?}");
        }
        let plan = names(&show(&all, &open("schedule a report")));
        assert!(plan.iter().any(|n| n.starts_with("schedule_")), "{plan:?}");

        // A small set is not touched.
        let small = [tool("a_b", "x"), tool("c_d", "y")];
        assert_eq!(names(&show(&small, &BTreeSet::new())), ["a_b", "c_d"]);
    }

    /// Meaning = [money, other]. No words in common are needed.
    struct Fake;
    #[async_trait::async_trait]
    impl EmbeddingDriver for Fake {
        async fn embed(
            &self,
            texts: &[&str],
        ) -> Result<Vec<Vec<f32>>, crate::embedding::EmbeddingError> {
            Ok(texts
                .iter()
                .map(|t| {
                    let money = ["invoice", "bill"].iter().any(|w| t.contains(w));
                    vec![f32::from(u8::from(money)), f32::from(u8::from(!money))]
                })
                .collect())
        }
        fn dimensions(&self) -> usize {
            2
        }
    }

    #[tokio::test]
    async fn finds_skills_by_meaning_and_result() {
        let skill = |n: &str, d: &str, worked, failed| {
            let count = SkillCount {
                worked,
                failed,
                problem: String::new(),
            };
            (n.to_string(), d.to_string(), count)
        };
        let all = [
            skill("trip", "Book a hotel", 0, 0),
            skill("pay-a", "Handle an invoice", 0, 8),
            skill("pay-b", "Handle an invoice", 3, 0),
        ];
        // By meaning; the one that fails goes last.
        let got = find_skills("the electricity bill came", &all, Some(&Fake)).await;
        assert_eq!(got, ["pay-b", "pay-a"]);
        // By words, with no embedding model.
        assert_eq!(find_skills("book hotels", &all, None).await, ["trip"]);
        assert!(find_skills("hello there", &all, None).await.is_empty());
    }
}
