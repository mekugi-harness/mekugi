use super::*;
use crate::compile_answer;
use pretty_assertions::assert_eq;

#[derive(Default)]
struct Consumer {
    text: String,
    view: String,
    revision: u32,
}

impl Consumer {
    fn apply(&mut self, update: Update) {
        if update.reset {
            *self = Self::default();
        }
        self.text.push_str(&update.text_delta);
        if update.clear {
            self.view.clear();
            self.revision = 0;
        }
        if let Some(patch) = update.ui {
            assert_eq!(patch.revision, self.revision + 1);
            self.revision += 1;
            self.view.replace_range(
                patch.start as usize..(patch.start + patch.remove) as usize,
                &patch.insert,
            );
            serde_json::from_str::<serde_json::Value>(&self.view).unwrap();
        }
    }

    fn check(&self, compiler: &AnswerCompiler) {
        assert_eq!(
            compiler.snapshot(),
            Snapshot {
                text: &self.text,
                ui: (self.revision != 0).then_some(Tail {
                    revision: self.revision,
                    view: &self.view
                }),
            }
        );
    }
}

#[test]
fn revisions_are_authoritative_and_prefix_extensions_keep_the_base() {
    let mut compiler = AnswerCompiler::default();
    let mut client = Consumer::default();
    let mut source = "intro\n```mekugi-ui\n<Text>金 42".to_owned();
    client.apply(compiler.replace(&source));
    assert!(client.view.contains("金 42"));
    let same = compiler.replace(&source);
    assert!(!same.reset && same.ui.is_none() && same.text_delta.is_empty() && !same.clear);
    source.push('0');
    let more = compiler.replace(&source);
    assert!(!more.reset && more.ui.is_some());
    client.apply(more);
    source = source.replace("intro", "訂正").replace("420", "40");
    let rewrite = compiler.replace(&source);
    assert!(rewrite.reset);
    client.apply(rewrite);
    client.check(&compiler);
    assert!(client.view.contains("金 40"));
    client.apply(compiler.replace(""));
    client.check(&compiler);
    assert!(client.text.is_empty() && client.view.is_empty());
}

#[test]
fn random_batches_single_scalars_and_cancel_match_final_compilation() {
    let source = "表 📚\n```mekugi-ui\nconst n = 5;\n<Text>€{n * 3}</Text>\n```\nnext\n```mekugi-ui\n<Text>💙</Text>\n<Text>incomplete {n *";
    let mut expected = source.to_string();
    compile_answer(&mut expected);
    assert!(expected.contains("mekugi-view"));
    for seed in 0..50u32 {
        let mut compiler = AnswerCompiler::default();
        let mut client = Consumer::default();
        let mut rng = seed;
        let mut start = 0;
        for (i, ch) in source.char_indices() {
            let end = i + ch.len_utf8();
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            if seed == 0 || rng.is_multiple_of(7) {
                client.apply(if seed % 2 == 0 {
                    compiler.push(&source[start..end])
                } else {
                    compiler.replace(&source[..end])
                });
                client.check(&compiler);
                start = end;
            }
        }
        client.apply(compiler.finish(&source[start..]));
        assert_eq!(client.text, expected);
        assert!(client.view.is_empty());
    }
}

#[test]
fn split_closer_does_not_count_against_the_source_budget() {
    let mut body = "<Text>ok</Text>".to_owned();
    body.push_str(&" ".repeat(crate::MAX_FIGURE_JSON_BYTES - body.len() - 1));
    let mut compiler = AnswerCompiler::default();
    let mut client = Consumer::default();
    client.apply(compiler.push(&format!("```mekugi-ui\n{body}\n")));
    client.apply(compiler.push("`"));
    client.apply(compiler.finish("``"));
    assert!(client.text.starts_with("```mekugi-view\n"));
}
