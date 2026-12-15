use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokenizers::Tokenizer;

use crate::domain::{NormalizedQuestion, render_state};

#[derive(Debug, Clone)]
pub struct TokenizedQuestion {
    pub ids: Vec<i32>,
    pub marker_positions: Vec<usize>,
}

#[derive(Clone)]
pub struct LayaTokenizer {
    tokenizer: Tokenizer,
    cls_id: i32,
    sep_id: i32,
    mask_id: i32,
    mask_token: &'static str,
}

impl LayaTokenizer {
    pub fn load(path: &Path) -> Result<Self> {
        let tokenizer = Tokenizer::from_file(path).map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let cls_id = token_id(&tokenizer, "<bos>")
            .or_else(|| token_id(&tokenizer, "<cls>"))
            .or_else(|| token_id(&tokenizer, "[CLS]"))
            .context("tokenizer has no supported CLS token")?;
        let sep_id = token_id(&tokenizer, "<eos>")
            .or_else(|| token_id(&tokenizer, "<sep>"))
            .or_else(|| token_id(&tokenizer, "[SEP]"))
            .context("tokenizer has no supported SEP token")?;
        let (mask_id, mask_token) = if let Some(id) = token_id(&tokenizer, "<mask>") {
            (id, "<mask>")
        } else {
            (
                token_id(&tokenizer, "[MASK]").context("tokenizer has no supported MASK token")?,
                "[MASK]",
            )
        };
        Ok(Self {
            tokenizer,
            cls_id: cls_id as i32,
            sep_id: sep_id as i32,
            mask_id: mask_id as i32,
            mask_token,
        })
    }

    pub fn encode_without_special_tokens(&self, text: &str) -> Result<Vec<i32>> {
        let encoding = self
            .tokenizer
            .encode(text, false)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        Ok(encoding.get_ids().iter().map(|id| *id as i32).collect())
    }

    pub fn build_sequence(
        &self,
        state: &Value,
        question: &NormalizedQuestion,
        max_len: usize,
        head_max_len: usize,
    ) -> Result<TokenizedQuestion> {
        let state_ids = self.encode_state(state)?;
        self.build_sequence_encoded(&state_ids, question, max_len, head_max_len)
    }

    pub fn encode_state(&self, state: &Value) -> Result<Vec<i32>> {
        self.encode_without_special_tokens(&render_state(state)?.replace(self.mask_token, " "))
    }

    pub fn build_sequence_encoded(
        &self,
        state_ids: &[i32],
        question: &NormalizedQuestion,
        max_len: usize,
        head_max_len: usize,
    ) -> Result<TokenizedQuestion> {
        let mask_token = self.mask_token;
        let instructions = question.instructions.replace(mask_token, " ");
        let head_text = format!("{} question: {}", question.kind.as_str(), instructions);
        let mut head_ids = self.encode_without_special_tokens(&head_text)?;

        let mut option_ids = Vec::with_capacity(question.option_texts.len());
        for option in &question.option_texts {
            let option = option.replace(mask_token, " ");
            let mut ids = Vec::with_capacity(49);
            ids.push(self.mask_id);
            let mut encoded = self.encode_without_special_tokens(&format!(" {option}"))?;
            encoded.truncate(48);
            ids.extend(encoded);
            option_ids.push(ids);
        }

        let option_tokens: usize = option_ids.iter().map(Vec::len).sum();
        let mut option_budget = head_max_len.saturating_sub(option_tokens);
        if option_budget < 16 {
            let per = std::cmp::max(
                4,
                head_max_len.saturating_sub(16) / std::cmp::max(1, option_ids.len()),
            );
            for option in &mut option_ids {
                option.truncate(per);
            }
            option_budget = head_max_len.saturating_sub(option_ids.iter().map(Vec::len).sum());
        }
        head_ids.truncate(std::cmp::max(8, option_budget));

        let mut ids = Vec::with_capacity(max_len);
        ids.push(self.cls_id);
        ids.extend(head_ids);
        ids.push(self.sep_id);

        let mut markers = Vec::with_capacity(option_ids.len());
        for option in option_ids {
            markers.push(ids.len());
            ids.extend(option);
        }
        ids.push(self.sep_id);

        let room = max_len.saturating_sub(ids.len() + 1);
        ids.extend(state_ids.iter().take(room).copied());
        ids.push(self.sep_id);
        ids.truncate(max_len);
        markers.retain(|position| *position < max_len);
        if markers.len() != question.option_count() {
            bail!(
                "question `{}` options exceed head budget or max length",
                question.id
            )
        }
        Ok(TokenizedQuestion {
            ids,
            marker_positions: markers,
        })
    }
}

fn token_id(tokenizer: &Tokenizer, token: &str) -> Option<u32> {
    tokenizer.get_vocab(true).get(token).copied()
}
