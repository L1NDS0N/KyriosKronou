//! Simulações portadas de `tests/test-retention-simulations.js` e
//! `test-sync-retention-folders.js`: mesmo arquivo gerado, mesma política,
//! mesmo conjunto EXATO de sobreviventes, escrito à mão a partir do
//! calendário. Nasceram do incidente "idade 180 dias + uma por mês por 24
//! meses apagou o histórico inteiro".

use std::collections::HashSet;

use chrono::NaiveDate;

use super::analyze::{analyze, Opts};
use super::dates::DAY_MS;
use super::plan::{group_files, plan_deletion, FileEntry, Plan};
use super::policy::{compile, DateSource, Policy, Rule};

/// Terça 2026-09-15, 12:00 UTC.
const NOW: i64 = 1_789_473_600_000;
const TODAY: i64 = NOW - 12 * 3600 * 1000;

fn ms(ymd: &str) -> i64 {
    NaiveDate::parse_from_str(ymd, "%Y-%m-%d").unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis()
}
fn compact(t: i64) -> String {
    chrono::DateTime::from_timestamp_millis(t).unwrap().format("%Y%m%d").to_string()
}

/// Um backup-AAAAMMDD.zip por dia, gravado às 03:00, de `days` atrás até hoje.
fn daily(days: i64) -> Vec<FileEntry> {
    (0..days).map(|i| {
        let t = TODAY - i * DAY_MS;
        FileEntry { rel: format!("backup-{}.zip", compact(t)), size: 1024, mtime_ms: t + 3 * 3600 * 1000 }
    }).collect()
}

fn range(from: &str, to: &str) -> Vec<String> {
    let mut out = vec![];
    let mut t = ms(from);
    while t <= ms(to) {
        out.push(format!("backup-{}.zip", compact(t)));
        t += DAY_MS;
    }
    out
}

/// Como o `run` do teste do Electron: `{Enabled, MinKeep: 0, ...cfg}` — o
/// caso de teste sobrescreve a base, nunca o contrário.
fn base() -> Policy {
    Policy { enabled: true, min_keep: 0, date_source: DateSource::Names, ..Default::default() }
}

fn run(files: &[FileEntry], p: Policy) -> (Plan, Vec<String>) {
    let c = compile(&p).expect("política válida");
    let plan = plan_deletion(files.to_vec(), &c, NOW);
    let gone: HashSet<_> = plan.delete.iter().map(|d| d.rel.clone()).collect();
    let mut s: Vec<String> = files.iter().map(|f| f.rel.clone()).filter(|r| !gone.contains(r)).collect();
    s.sort();
    (plan, s)
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn last_of_month(y: i32, m: u32) -> String {
    let next = if m == 12 { NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { NaiveDate::from_ymd_opt(y, m + 1, 1) }.unwrap();
    format!("backup-{}.zip", (next - chrono::Duration::days(1)).format("%Y%m%d"))
}

#[test]
fn idade_mais_mensal_o_incidente_de_producao() {
    let files = daily(3 * 365);
    let (plan, survivors) = run(&files, Policy { by_age: true, keep_days: 180, by_monthly: true, monthly_keep_months: 24, ..base() });
    // Idade: corte em 2026-03-19 12:00, então de 03-20 em diante fica inteiro.
    // Mensal: out/2024 .. fev/2026, o último dia de cada mês.
    let mut monthly = vec![];
    let (mut y, mut m) = (2024, 10);
    while (y, m) <= (2026, 2) {
        monthly.push(last_of_month(y, m));
        (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    }
    assert_eq!(monthly.len(), 17);
    assert_eq!(survivors, sorted([range("2026-03-20", "2026-09-15"), monthly.clone()].concat()));
    assert_eq!(survivors.len(), 180 + 17);
    assert_eq!(sorted(plan.kept.iter().map(|k| k.rel.clone()).collect()), sorted(monthly));
    assert!(plan.kept.iter().all(|k| k.reason == "monthly"));
    assert!(plan.kept.iter().any(|k| k.detail == "2024-10") && plan.kept.iter().any(|k| k.detail == "2026-02"));
    assert!(plan.delete.iter().all(|d| d.reason == "age" && d.date.as_deref().is_some_and(|x| x.ends_with("T00:00:00.000Z"))));
    assert!(plan.delete.iter().any(|d| d.rel == "backup-20240930.zip"));
    assert_eq!(plan.delete.len(), files.len() - survivors.len());
}

#[test]
fn semanal_guarda_o_domingo_de_cada_semana_antiga() {
    let (plan, s) = run(&daily(200), Policy { by_age: true, keep_days: 30, by_weekly: true, weekly_keep_weeks: 8, ..base() });
    let sundays = vec!["backup-20260802.zip".to_string(), "backup-20260809.zip".into(), "backup-20260816.zip".into()];
    assert_eq!(s, sorted([range("2026-08-17", "2026-09-15"), sundays].concat()));
    assert_eq!(sorted(plan.kept.iter().map(|k| k.detail.clone()).collect()), vec!["2026-W31", "2026-W32", "2026-W33"]);
}

#[test]
fn quinzenal_guarda_o_ultimo_dia_de_cada_quinzena() {
    let (plan, s) = run(&daily(200), Policy { by_age: true, keep_days: 30, by_biweekly: true, biweekly_keep_periods: 6, ..base() });
    let ends: Vec<String> = ["20260630", "20260715", "20260731", "20260815"].iter().map(|d| format!("backup-{d}.zip")).collect();
    assert_eq!(s, sorted([range("2026-08-17", "2026-09-15"), ends].concat()));
    assert_eq!(sorted(plan.kept.iter().map(|k| k.detail.clone()).collect()), vec!["2026-06-Q2", "2026-07-Q1", "2026-07-Q2", "2026-08-Q1"]);
}

#[test]
fn semanal_e_mensal_juntos_cada_um_protege_as_suas() {
    let (_, s) = run(&daily(400), Policy { by_age: true, keep_days: 14, by_weekly: true, weekly_keep_weeks: 4, by_monthly: true, monthly_keep_months: 6, ..base() });
    let extra: Vec<String> = ["20260830", "20260430", "20260531", "20260630", "20260731", "20260831"].iter().map(|d| format!("backup-{d}.zip")).collect();
    assert_eq!(s, sorted([range("2026-09-02", "2026-09-15"), extra].concat()));
}

#[test]
fn quantidade_com_mensal() {
    let (_, s) = run(&daily(120), Policy { by_count: true, keep_count: 10, by_monthly: true, monthly_keep_months: 3, ..base() });
    assert_eq!(s, sorted([range("2026-09-06", "2026-09-15"), vec!["backup-20260731.zip".into(), "backup-20260831.zip".into()]].concat()));
}

#[test]
fn espaco_libera_do_mais_antigo_mas_pula_protegidos() {
    let files: Vec<_> = daily(90).into_iter().map(|f| FileEntry { size: 1 << 30, ..f }).collect();
    let (plan, s) = run(&files, Policy { by_size: true, free_gb: 20.0, by_monthly: true, monthly_keep_months: 3, ..base() });
    // 20 GB no total; o 31/07 protegido ocupa 1 GB, então ficam os 19 mais novos.
    assert_eq!(s, sorted([range("2026-08-28", "2026-09-15"), vec!["backup-20260731.zip".into()]].concat()));
    assert!(plan.delete.iter().all(|d| d.reason == "size" && d.detail == "20GB"));
}

#[test]
fn min_keep_protege_os_mais_novos_de_qualquer_regra() {
    let (plan, s) = run(&daily(60), Policy { by_age: true, keep_days: 1, min_keep: 5, ..base() });
    assert_eq!(s, range("2026-09-11", "2026-09-15"));
    assert!(plan.kept.iter().all(|k| k.reason == "minKeep"));
}

#[test]
fn so_regra_de_guarda_mantem_so_as_copias_periodicas() {
    let (plan, s) = run(&daily(120), Policy { by_monthly: true, monthly_keep_months: 3, ..base() });
    assert_eq!(s, vec!["backup-20260731.zip", "backup-20260831.zip", "backup-20260915.zip"]);
    assert!(plan.delete.iter().all(|d| d.reason == "notPeriodic"));
}

#[test]
fn pasta_datada_vive_ou_morre_inteira() {
    let files: Vec<FileEntry> = daily(400).into_iter().flat_map(|f| {
        let d = &f.rel[7..15];
        let folder = format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..]);
        [FileEntry { rel: format!("{folder}/db.sql"), ..f.clone() }, FileEntry { rel: format!("{folder}/files.zip"), ..f }]
    }).collect();
    let (_, s) = run(&files, Policy { by_age: true, keep_days: 7, by_monthly: true, monthly_keep_months: 2, extensions: Some(vec![]), ..base() });
    let mut folders: Vec<&str> = s.iter().map(|r| r.split('/').next().unwrap()).collect();
    folders.dedup();
    assert_eq!(folders, vec!["2026-08-31", "2026-09-09", "2026-09-10", "2026-09-11", "2026-09-12", "2026-09-13", "2026-09-14", "2026-09-15"]);
    assert_eq!(s.len(), folders.len() * 2);
}

#[test]
fn modo_metadata_data_pelo_mtime() {
    let files: Vec<_> = daily(400).into_iter().enumerate().map(|(i, f)| FileEntry { rel: format!("dump_{i:04}.sql"), ..f }).collect();
    let p = Policy { date_source: DateSource::Metadata, by_age: true, keep_days: 30, by_monthly: true, monthly_keep_months: 4, extensions: Some(vec![".sql".into()]), ..base() };
    let (_, s) = run(&files, p);
    let mut expected: Vec<String> = (0..=29).map(|i| format!("dump_{i:04}.sql")).collect();
    expected.extend(["dump_0046.sql".into(), "dump_0077.sql".into()]);
    assert_eq!(s, sorted(expected));
}

#[test]
fn modo_nomes_ignora_mtime_enganoso_de_backup_restaurado() {
    let files: Vec<_> = daily(100).into_iter().map(|f| FileEntry { mtime_ms: NOW - 3600 * 1000, ..f }).collect();
    let (_, s) = run(&files, Policy { by_age: true, keep_days: 30, by_monthly: true, monthly_keep_months: 3, ..base() });
    assert_eq!(s, sorted([range("2026-08-17", "2026-09-15"), vec!["backup-20260731.zip".into()]].concat()));
}

#[test]
fn filtro_de_formato_vem_antes_de_tudo() {
    let mut files = daily(60);
    files.push(FileEntry { rel: "notas-20200101.txt".into(), size: 1, mtime_ms: 1 });
    files.push(FileEntry { rel: "zip/leia.ZIP".into(), size: 1, mtime_ms: 1 });
    let (plan, _) = run(&files, Policy { by_age: true, keep_days: 7, ..base() });
    assert!(plan.delete.iter().all(|d| d.rel.to_lowercase().ends_with(".zip")), "o .txt nunca é tocado");
    assert!(plan.delete.iter().any(|d| d.rel == "zip/leia.ZIP"), "extensão sem diferenciar maiúsculas; pasta 'zip' não é extensão");
}

#[test]
fn subpastas_giram_cada_uma_no_seu_relogio() {
    // diario/: um por dia; mensal/: um por mês. "Manter 5" vale por subpasta.
    let mut files = vec![];
    for f in daily(60) {
        let d = &f.rel[7..15];
        files.push(FileEntry { rel: format!("diario/{}-{}-{}/db.zip", &d[..4], &d[4..6], &d[6..]), ..f });
    }
    for m in 1..=8 {
        files.push(FileEntry { rel: format!("mensal/2026-{m:02}-01/db.zip"), size: 1, mtime_ms: ms(&format!("2026-{m:02}-01")) });
    }
    let groups = group_files(&files, None, NOW);
    assert_eq!(groups.iter().map(|g| g.rel.as_str()).collect::<Vec<_>>(), vec!["diario", "mensal"]);
    let (plan, s) = run(&files, Policy { by_count: true, keep_count: 5, ..base() });
    assert_eq!(s.iter().filter(|r| r.starts_with("diario/")).count(), 5);
    assert_eq!(s.iter().filter(|r| r.starts_with("mensal/")).count(), 5, "não é julgada pela rotação da vizinha");
    assert_eq!(plan.folders.len(), 2);
    assert!(plan.delete.iter().all(|d| d.folder == d.rel.split('/').next().unwrap()));
}

#[test]
fn desligada_ou_pasta_vazia_nao_apaga_nada() {
    let c = compile(&Policy::default()).unwrap();
    assert!(plan_deletion(daily(30), &c, NOW).delete.is_empty());
    let c = compile(&Policy { by_age: true, keep_days: 1, ..base() }).unwrap();
    assert!(plan_deletion(vec![], &c, NOW).delete.is_empty());
    assert!(matches!(c.rules[0], Rule::Age { days: 1 }));
}

#[test]
fn analise_sugere_idade_e_quantidade_para_conteudo_datado() {
    let files: Vec<_> = daily(40).into_iter().step_by(1).collect();
    let a = analyze(&files, &Opts { use_names: true, use_metadata: true, pattern: None }, NOW);
    let f = &a.folders[0];
    assert_eq!((f.pattern, f.median_gap_days, f.with_dates), ("datedFiles", Some(1), 40));
    assert!(a.suggested.by_age && a.suggested.by_count);
    assert_eq!((a.suggested.keep_days, a.suggested.keep_count), (7, 11));

    let flat = vec![FileEntry { rel: "relatorio.pdf".into(), size: 1, mtime_ms: 0 }];
    let a = analyze(&flat, &Opts { use_names: true, use_metadata: false, pattern: None }, NOW);
    assert_eq!(a.folders[0].pattern, "flat");
    assert!(a.suggested.by_size && !a.suggested.by_age);
    assert_eq!(a.folders[0].ignored, vec!["relatorio.pdf"]);
}
