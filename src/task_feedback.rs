//! Descriptive error/coverage feedback. No fitted thresholds or safety promises.
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Clone)]
struct Observation {
    case: String,
    question: String,
    language: String,
    kind: String,
    confidence: f64,
    wrong: bool,
}
fn observations(cases: &[Value]) -> Vec<Observation> {
    let mut result = Vec::new();
    for case in cases {
        if !case["contract_error"].is_null() {
            continue;
        }
        let Some(expected) = case["expected"].as_object() else {
            continue;
        };
        for (id, label) in expected {
            let answer = &case["response"]["answers"][id];
            let kind = label["type"].as_str().unwrap_or("");
            let measured = match kind {
                "choice" => answer["choice"].as_str().and_then(|selected| {
                    answer["probabilities"][selected]
                        .as_f64()
                        .map(|p| (p, answer["choice"] != label["label"]))
                }),
                "noul" => answer["noul"].as_f64().and_then(|p| {
                    label["value"]
                        .as_bool()
                        .map(|target| (p.max(1.0 - p), (p >= 0.5) != target))
                }),
                "score" => {
                    // Use the ordinal level's probability, never the model's entropy/concentration confidence.
                    let levels = case["request"]["questions"][id]["criteria"].as_array();
                    levels.and_then(|levels| {
                        let selected = levels
                            .iter()
                            .enumerate()
                            .filter_map(|(index, _)| {
                                answer["probabilities"][index.to_string()]
                                    .as_f64()
                                    .map(|p| (index, p))
                            })
                            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)));
                        selected.and_then(|(index, p)| {
                            label["level"]
                                .as_u64()
                                .map(|target| (p, index as u64 != target))
                        })
                    })
                }
                _ => None,
            };
            if let Some((confidence, wrong)) =
                measured.filter(|(p, _)| p.is_finite() && (0.0..=1.0).contains(p))
            {
                result.push(Observation {
                    case: case["id"].as_str().unwrap_or("").into(),
                    question: id.clone(),
                    language: case["language"].as_str().unwrap_or("unknown").into(),
                    kind: kind.into(),
                    confidence,
                    wrong,
                });
            }
        }
    }
    result
}
fn wilson(errors: usize, n: usize) -> Value {
    if n == 0 {
        return Value::Null;
    }
    let z = 1.959963984540054;
    let n = n as f64;
    let p = errors as f64 / n;
    let d = 1.0 + z * z / n;
    let center = (p + z * z / (2.0 * n)) / d;
    let half = z * ((p * (1.0 - p) + z * z / (4.0 * n)) / n).sqrt() / d;
    json!({"lower":(center-half).max(0.0),"upper":(center+half).min(1.0)})
}
fn aggregate(rows: &[&Observation]) -> Value {
    let errors = rows.iter().filter(|v| v.wrong).count();
    let high = rows
        .iter()
        .filter(|v| v.confidence >= 0.9)
        .collect::<Vec<_>>();
    let curve=[0.0,0.5,0.6,0.7,0.8,0.9,0.95,0.99].into_iter().map(|threshold|{
        let accepted=rows.iter().filter(|v|v.confidence>=threshold).collect::<Vec<_>>();
        let mistakes=accepted.iter().filter(|v|v.wrong).count();
        json!({"threshold":threshold,"accepted":accepted.len(),"errors":mistakes,"coverage":if rows.is_empty(){None}else{Some(accepted.len() as f64/rows.len() as f64)},"error_rate":if accepted.is_empty(){None}else{Some(mistakes as f64/accepted.len() as f64)},"error_rate_wilson_95":wilson(mistakes,accepted.len())})
    }).collect::<Vec<_>>();
    json!({"count":rows.len(),"errors":errors,"error_rate":if rows.is_empty(){None}else{Some(errors as f64/rows.len() as f64)},"error_rate_wilson_95":wilson(errors,rows.len()),"high_probability":{"threshold":0.9,"count":high.len(),"errors":high.iter().filter(|v|v.wrong).count()},"threshold_curve":curve})
}
pub fn report(cases: &[Value], split: Option<&Value>) -> Value {
    let rows = observations(cases);
    let mut languages = BTreeMap::<String, Vec<&Observation>>::new();
    for row in &rows {
        languages.entry(row.language.clone()).or_default().push(row);
    }
    let by_kind = |rs: &[&Observation]| {
        ["choice", "noul", "score"]
            .into_iter()
            .map(|kind| {
                (
                    kind,
                    aggregate(
                        &rs.iter()
                            .copied()
                            .filter(|v| v.kind == kind)
                            .collect::<Vec<_>>(),
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let all = rows.iter().collect::<Vec<_>>();
    json!({"role":split.map(|v|v["role"].clone()).unwrap_or(json!("descriptive")),"by_type":by_kind(&all),"by_language":languages.iter().map(|(language,rs)|(language,by_kind(rs))).collect::<BTreeMap<_,_>>(),"wrong_cases":rows.iter().filter(|v|v.wrong).map(|v|json!({"case_id":v.case,"question_id":v.question,"language":v.language,"type":v.kind,"selected_label_probability":v.confidence,"high_probability":v.confidence>=0.9})).collect::<Vec<_>>(),"probability_definition":{"choice":"probability of the selected label","noul":"max(p_yes, 1-p_yes), decision at 0.5","score":"probability of the argmax ordinal level; errors compare that level with the target; expected-score MAE remains a separate metric"},"contract_failures_excluded":cases.iter().filter(|c|!c["contract_error"].is_null()).count(),"limits":"Unfitted descriptive thresholds. Probabilities are not verified calibrated correctness. Wilson 95% intervals are binomial-assumption references for these observations; related templates, local labels and group-disjoint holdout do not represent future traffic or prove unseen training data. No threshold is selected and no safety guarantee is made."})
}
/// Export only language groups declared by the decision catalog. Custom names stay private.
pub fn shareable_languages(value: &Value) -> Value {
    value
        .as_object()
        .map(|map| {
            Value::Object(
                map.iter()
                    .filter(|(language, _)| {
                        ["en", "zh", "ja", "multi"].contains(&language.as_str())
                    })
                    .map(|(key, v)| (key.clone(), v.clone()))
                    .collect(),
            )
        })
        .unwrap_or(Value::Null)
}
/// Sharing removes the case/question IDs and custom language group names.
pub fn shareable(feedback: &Value) -> Value {
    let mut result = feedback.clone();
    if let Some(map) = result.as_object_mut() {
        map.remove("wrong_cases");
        if let Some(languages) = map.get_mut("by_language") {
            *languages = shareable_languages(languages);
        }
    }
    result
}
