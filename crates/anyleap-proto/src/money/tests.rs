use super::matching::*;
use super::parse::*;
use super::rules::*;
use super::types::*;

/// An owned notification for the tests; the parser reads it through `MoneyNotice`.
struct TestNotif {
    key: String,
    package: String,
    app_label: String,
    title: String,
    text: String,
    posted_unix: i64,
}

fn make_notif(pkg: &str, key: &str, title: &str, text: &str, posted_unix: i64) -> TestNotif {
    TestNotif {
        key: key.to_string(),
        package: pkg.to_string(),
        app_label: "Example App".to_string(),
        title: title.to_string(),
        text: text.to_string(),
        posted_unix,
    }
}

fn parse_notification_for_sources(
    loaded: &LoadedRules,
    hw_serial: &str,
    item: &TestNotif,
    policy: &AppNotificationPolicy,
    now_unix: i64,
    rule_salt: &[u8; 32],
) -> Option<ParsedMoneyOutcome> {
    if policy.retention == RetentionPolicy::None {
        return None;
    }
    let notice = MoneyNotice {
        key: &item.key,
        package: &item.package,
        app_label: &item.app_label,
        title: &item.title,
        text: &item.text,
        posted_unix: item.posted_unix,
        identity_unix: item.posted_unix,
    };
    parse_notice(
        loaded,
        hw_serial,
        &notice,
        &policy.money_sources,
        now_unix,
        rule_salt,
    )
}

fn policy_with_sources(
    retention: RetentionPolicy,
    sources: Vec<MoneySourceConfig>,
) -> AppNotificationPolicy {
    AppNotificationPolicy {
        retention,
        retention_days: 30,
        money_sources: sources,
        sensitive: true,
    }
}

fn src(id: &str, source_type: MoneySourceType, rule_template: &str) -> MoneySourceConfig {
    MoneySourceConfig {
        id: id.to_string(),
        source_type,
        rule_template: rule_template.to_string(),
        enabled: true,
        label: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_tx(
    id: &str,
    pkg: &str,
    source_id: &str,
    source_type: MoneySourceType,
    direction: TxDirection,
    amount_minor: i64,
    currency: &str,
    timestamp_ms: i64,
) -> StoredTransaction {
    StoredTransaction {
        id: id.to_string(),
        dedupe_id: format!("HW1::{id}::1"),
        hw_serial: "HW1".to_string(),
        package: pkg.to_string(),
        source_id: source_id.to_string(),
        app_label: "Example".to_string(),
        source_type,
        sub_account: None,
        direction,
        amount_minor,
        scale: 2,
        currency: currency.to_string(),
        category: "Spending".to_string(),
        classification: TxClassification::Normal,
        manual_classification: None,
        manual_category: None,
        transfer_pair_id: None,
        linked_liability_event_id: None,
        linked_liability_source_id: None,
        linked_sub_account: None,
        transfer_hint: None,
        similarity_hash: None,
        statement_due_minor: None,
        statement_due_unix: None,
        timestamp_ms,
        rule_id: "r_test".to_string(),
        note: None,
    }
}

fn make_bill_paid(
    id: &str,
    pkg: &str,
    source_id: &str,
    source_type: MoneySourceType,
    sub_account: Option<&str>,
    timestamp_ms: i64,
) -> LiabilityEvent {
    LiabilityEvent {
        id: id.to_string(),
        dedupe_id: format!("HW1::{id}::1"),
        hw_serial: "HW1".to_string(),
        package: pkg.to_string(),
        source_id: source_id.to_string(),
        app_label: "Example Liability".to_string(),
        source_type,
        event_type: LiabilityEventType::BillPaid,
        sub_account: sub_account.map(str::to_string),
        status: LiabilityEventStatus::UnmatchedNeedsReview,
        linked_tx_id: None,
        resolved_amount_minor: None,
        resolved_currency: None,
        scale: None,
        manual_locked: false,
        duplicate_of: None,
        timestamp_ms,
        rule_id: "r_bill".to_string(),
    }
}

fn strip_hash_and_salt_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for key in [
                "ruleSalt",
                "subAccount",
                "linkedSubAccount",
                "similarityHash",
                "rule_salt",
                "sub_account",
                "linked_sub_account",
                "similarity_hash",
            ] {
                map.remove(key);
            }
            for v in map.values_mut() {
                strip_hash_and_salt_fields(v);
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                strip_hash_and_salt_fields(v);
            }
        }
        _ => {}
    }
}

fn serialize_without_hashes<T: serde::Serialize>(value: &T) -> String {
    let mut json = serde_json::to_value(value).unwrap();
    strip_hash_and_salt_fields(&mut json);
    serde_json::to_string(&json).unwrap()
}

#[test]
fn serialize_without_hashes_strips_hashes_and_still_catches_plaintext_leaks() {
    let mut tx = make_tx(
        "t1",
        "com.example.bank",
        "bank_1",
        MoneySourceType::Bank,
        TxDirection::Out,
        100,
        "IDR",
        1_700_000_000,
    );
    tx.similarity_hash = Some(format!("sim_{}", "4111".repeat(6)));
    tx.linked_sub_account = Some(format!("sa_{}", "9012".repeat(16)));

    let bill = make_bill_paid(
        "b1",
        "com.example.shop",
        "cc_1",
        MoneySourceType::CreditCard,
        Some(&format!("sa_{}", "0042".repeat(16))),
        1_700_000_001,
    );

    let mut vault = TransactionsVault {
        rule_salt: [0x42; 32],
        transactions: vec![tx],
        liability_events: vec![bill],
        ..Default::default()
    };

    let clean = serialize_without_hashes(&vault);
    assert!(!clean.contains("0042"));
    assert!(!clean.contains("4111"));
    assert!(!clean.contains("9012"));

    vault.transactions[0].category = "Card 0042".to_string();
    let leaked = serialize_without_hashes(&vault);
    assert!(leaked.contains("0042"));
}

#[test]
fn parse_localized_amount_handles_all_formats_and_rejects_invalid() {
    assert_eq!(
        parse_localized_amount("1,021,403.00", Some("IDR"), NumberFormat::Auto),
        Some((102_140_300, 2))
    );
    assert_eq!(
        parse_localized_amount("1,021,403.00", Some("USD"), NumberFormat::DotDecimal),
        Some((102_140_300, 2))
    );
    assert_eq!(
        parse_localized_amount("1.021.403,00", Some("IDR"), NumberFormat::Auto),
        Some((102_140_300, 2))
    );
    assert_eq!(
        parse_localized_amount("1.021.403,00", Some("IDR"), NumberFormat::CommaDecimal),
        Some((102_140_300, 2))
    );
    assert_eq!(
        parse_localized_amount("45.000", Some("IDR"), NumberFormat::Auto),
        Some((4_500_000, 2))
    );
    assert_eq!(
        parse_localized_amount("45.000", None, NumberFormat::CommaDecimal),
        Some((4_500_000, 2))
    );
    assert_eq!(
        parse_localized_amount("120000", Some("IDR"), NumberFormat::Auto),
        Some((12_000_000, 2))
    );
    assert_eq!(
        parse_localized_amount("12.50", Some("USD"), NumberFormat::Auto),
        Some((1_250, 2))
    );
    assert_eq!(
        parse_localized_amount("12,50", Some("EUR"), NumberFormat::Auto),
        Some((1_250, 2))
    );
    assert_eq!(
        parse_localized_amount("-500", Some("IDR"), NumberFormat::Auto),
        None
    );
    assert_eq!(
        parse_localized_amount("12rb", Some("IDR"), NumberFormat::Auto),
        None
    );
    assert_eq!(
        parse_localized_amount("1..23", Some("IDR"), NumberFormat::Auto),
        None
    );
}

#[test]
fn parser_covers_all_14_shapes_with_generic_templates() {
    let rules = load_rules_from_strings(DEFAULT_RULES_JSON, None);
    let salt = [7u8; 32];

    // Shape 1: Bank OUT with category after "at"
    let bank_policy = policy_with_sources(
        RetentionPolicy::Transactions,
        vec![src("bank_1", MoneySourceType::Bank, "generic_bank")],
    );
    let n1 = make_notif(
        "com.example.bank",
        "k1",
        "Financial Diary",
        "You spent IDR 1,021,403.00 at Groceries.",
        1_700_000_001,
    );
    let r1 = parse_notification_for_sources(&rules, "HW1", &n1, &bank_policy, 1_700_000_001, &salt);
    let Some(ParsedMoneyOutcome::Transaction(tx1)) = r1 else {
        panic!("Shape 1 should parse as transaction");
    };
    assert_eq!(tx1.direction, TxDirection::Out);
    assert_eq!(tx1.amount_minor, 102_140_300);
    assert_eq!(tx1.currency, "IDR");
    assert_eq!(tx1.category, "Groceries");

    // Shape 2: Bank IN with masked sender hashed & dropped and category after "at"
    let n2 = make_notif(
        "com.example.bank",
        "k2",
        "Financial Diary",
        "You received IDR 2,500,000.00 from J*** D*** at Income category.",
        1_700_000_002,
    );
    let r2 = parse_notification_for_sources(&rules, "HW1", &n2, &bank_policy, 1_700_000_002, &salt);
    let Some(ParsedMoneyOutcome::Transaction(tx2)) = r2 else {
        panic!("Shape 2 should parse as transaction");
    };
    assert_eq!(tx2.direction, TxDirection::In);
    assert_eq!(tx2.amount_minor, 250_000_000);
    assert_eq!(tx2.category, "Income");
    assert!(tx2.similarity_hash.is_some());
    let json2 = serialize_without_hashes(&tx2);
    assert!(!json2.contains("J***"));

    // Shapes 3..6: Shopping app using ONLY generic_credit_card template
    let shop_cc_policy = policy_with_sources(
        RetentionPolicy::Transactions,
        vec![src(
            "shop_cc",
            MoneySourceType::CreditCard,
            "generic_credit_card",
        )],
    );
    let n3 = make_notif(
        "com.example.shop",
        "k3",
        "Transaksi Kartu Kredit Sample Card",
        "Kamu baru transaksi pakai Sample Card. Transaksi senilai Rp 245.500,00 di Sample Roastery 25/11. Untuk Alex, klik di Sample Roastery.",
        1_700_000_003,
    );
    let r3 =
        parse_notification_for_sources(&rules, "HW1", &n3, &shop_cc_policy, 1_700_000_003, &salt);
    let Some(ParsedMoneyOutcome::Transaction(tx3)) = r3 else {
        panic!("Shape 3 should parse as credit_card OUT");
    };
    assert_eq!(tx3.source_type, MoneySourceType::CreditCard);
    assert_eq!(tx3.direction, TxDirection::Out);
    assert_eq!(tx3.amount_minor, 24_550_000);

    // Shape 4: credit card bill paid (amount-less) with cardLast4 hashed into sub_account
    let n4 = make_notif(
        "com.example.shop",
        "k4",
        "Transaksi Pembayaran Tagihan Kartu Kredit Anda Berhasil",
        "Pembayaran tagihan kartu kredit Sample Card untuk Alex: 4111-22**-****-0042 Anda BERHASIL pada tanggal 25 Nov",
        1_700_000_004,
    );
    let r4 =
        parse_notification_for_sources(&rules, "HW1", &n4, &shop_cc_policy, 1_700_000_004, &salt);
    let Some(ParsedMoneyOutcome::LiabilityEvent(ev4)) = r4 else {
        panic!("Shape 4 should parse as bill_paid");
    };
    assert_eq!(ev4.event_type, LiabilityEventType::BillPaid);
    assert!(ev4
        .sub_account
        .as_deref()
        .is_some_and(|s| s.starts_with("sa_")));
    let json4 = serialize_without_hashes(&ev4);
    assert!(!json4.contains("0042"));
    assert!(!json4.contains("4111"));

    // Shape 5: free shipping promo -> NOTHING
    let n5 = make_notif(
        "com.example.shop",
        "k5",
        "Misi kaak Alex",
        "Ada Gratis Ongkir juga untuk Alex 25/11...~ Udah liat promonya?",
        1_700_000_005,
    );
    assert_eq!(
        parse_notification_for_sources(&rules, "HW1", &n5, &shop_cc_policy, 1_700_000_005, &salt),
        None
    );

    // Shape 6: "12rb" promo -> NOTHING
    let n6 = make_notif(
        "com.example.shop",
        "k6",
        "👖 Sis, Baggy Jeans CUMA 12rb",
        "Atasan wanita juga lagi diskon di Sample Store Gajian Sale November 🤑",
        1_700_000_006,
    );
    assert_eq!(
        parse_notification_for_sources(&rules, "HW1", &n6, &shop_cc_policy, 1_700_000_006, &salt),
        None
    );

    // Shapes 7..13: E-wallet app with generic_ewallet + generic_paylater sources
    let wallet_policy = policy_with_sources(
        RetentionPolicy::Transactions,
        vec![
            src("ew_main", MoneySourceType::Ewallet, "generic_ewallet"),
            src("pl_main", MoneySourceType::Paylater, "generic_paylater"),
        ],
    );

    // Shape 7: ewallet OUT with transferHint: Repayment -> DebtPayment even unpaired
    let n7 = make_notif(
        "com.example.wallet1",
        "k7",
        "Uang terkirim! 🤝",
        "Kamu berhasil bayar sebesar Rp 150.000 buat InstallmentService",
        1_700_000_007,
    );
    let r7 =
        parse_notification_for_sources(&rules, "HW1", &n7, &wallet_policy, 1_700_000_007, &salt);
    let Some(ParsedMoneyOutcome::Transaction(tx7)) = r7 else {
        panic!("Shape 7 should parse as ewallet OUT");
    };
    assert_eq!(tx7.source_type, MoneySourceType::Ewallet);
    assert_eq!(tx7.direction, TxDirection::Out);
    assert_eq!(tx7.amount_minor, 15_000_000);
    assert_eq!(tx7.transfer_hint, Some(TransferHint::Repayment));
    assert_eq!(tx7.classification, TxClassification::DebtPayment);

    // Shape 8: paylater bill_paid (limit restored)
    let n8 = make_notif(
        "com.example.wallet1",
        "k8",
        "Yey! Pembayaran InstallmentService berhasil ✨",
        "Limit InstallmentService kamu juga udah keisi lagi, ya. Klik buat cek rinciannya.",
        1_700_000_008,
    );
    let r8 =
        parse_notification_for_sources(&rules, "HW1", &n8, &wallet_policy, 1_700_000_008, &salt);
    let Some(ParsedMoneyOutcome::LiabilityEvent(ev8)) = r8 else {
        panic!("Shape 8 should parse as paylater bill_paid");
    };
    assert_eq!(ev8.source_type, MoneySourceType::Paylater);
    assert_eq!(ev8.event_type, LiabilityEventType::BillPaid);

    // Shape 9: paylater bill_paid (tagihan berhasil + limit keisi)
    let n9 = make_notif(
        "com.example.wallet1",
        "k9",
        "Pembayaran tagihan berhasil ✅",
        "Limit InstallmentService kamu juga udah keisi lagi, ya. Horee! Klik buat cek rinciannya.",
        1_700_000_009,
    );
    let r9 =
        parse_notification_for_sources(&rules, "HW1", &n9, &wallet_policy, 1_700_000_009, &salt);
    let Some(ParsedMoneyOutcome::LiabilityEvent(ev9)) = r9 else {
        panic!("Shape 9 should parse as paylater bill_paid");
    };
    assert_eq!(ev9.source_type, MoneySourceType::Paylater);

    // Shape 10: utility payment without amount -> NOTHING (must NOT become bill_paid)
    let n10 = make_notif(
        "com.example.wallet1",
        "k10",
        "Yes, sukses bayar!",
        "Pembayaran Listrik Pascabayar kamu berhasil dibayar! Tos dulu, dong~",
        1_700_000_010,
    );
    assert_eq!(
        parse_notification_for_sources(&rules, "HW1", &n10, &wallet_policy, 1_700_000_010, &salt),
        None
    );

    // Shape 11: unfinished -> NOTHING
    let n11 = make_notif(
        "com.example.wallet1",
        "k11",
        "Hi Alex, lanjutin transaksi kamu yuk!",
        "Transaksi Token Listrik kamu dikit lagi selesai. Klik buat lanjutin.",
        1_700_000_011,
    );
    assert_eq!(
        parse_notification_for_sources(&rules, "HW1", &n11, &wallet_policy, 1_700_000_011, &salt),
        None
    );

    // Shape 12: unpaid VA reminder -> NOTHING
    let n12 = make_notif(
        "com.example.wallet1",
        "k12",
        "Selesaikan pembayaran VA sekarang, ya 🔔",
        "Nomor VA-nya berlaku selama 25 Nov. Silakan transfer Rp 120.000 ke Alex kirim ke Alex",
        1_700_000_012,
    );
    assert_eq!(
        parse_notification_for_sources(&rules, "HW1", &n12, &wallet_policy, 1_700_000_012, &salt),
        None
    );

    // Shape 13: reward coins (no currency) -> NOTHING
    let n13 = make_notif(
        "com.example.wallet1",
        "k13",
        "Criiing! Kamu dapet Loyalty Coins 💰",
        "Cihuy, kamu dapet 1.500 Loyalty Coins! Klik buat liat detailnya.",
        1_700_000_013,
    );
    assert_eq!(
        parse_notification_for_sources(&rules, "HW1", &n13, &wallet_policy, 1_700_000_013, &salt),
        None
    );

    // Shape 14: second e-wallet paylater bill_paid
    let wallet2_policy = policy_with_sources(
        RetentionPolicy::Transactions,
        vec![src("pl_2", MoneySourceType::Paylater, "generic_paylater")],
    );
    let n14 = make_notif(
        "com.example.wallet2",
        "k14",
        "DeferredPay",
        "Selamat! Pembayaran tagihan DeferredPay kamu telah diterima dan limit DeferredPay kamu akan segera dikembalikan.",
        1_700_000_014,
    );
    let r14 =
        parse_notification_for_sources(&rules, "HW1", &n14, &wallet2_policy, 1_700_000_014, &salt);
    let Some(ParsedMoneyOutcome::LiabilityEvent(ev14)) = r14 else {
        panic!("Shape 14 should parse as paylater bill_paid");
    };
    assert_eq!(ev14.source_type, MoneySourceType::Paylater);

    // Email app (zero money sources) -> NOTHING
    let email_policy = policy_with_sources(RetentionPolicy::History, vec![]);
    let n_email = make_notif(
        "com.example.mail",
        "k15",
        "Receipt IDR 250,000.00",
        "You spent IDR 250,000.00 at Store.",
        1_700_000_015,
    );
    assert_eq!(
        parse_notification_for_sources(
            &rules,
            "HW1",
            &n_email,
            &email_policy,
            1_700_000_015,
            &salt
        ),
        None
    );
}

#[test]
fn parser_supports_spec_54_fixtures_two_cards_and_user_rules_priority() {
    let user_json = r#"{
        "version": 1,
        "rules": [
            {
                "id": "broken-regex-rule",
                "enabled": true,
                "priority": 500,
                "package": "com.example.bank",
                "ruleTemplate": "*",
                "sourceTypes": ["bank"],
                "eventKind": "transaction",
                "direction": "out",
                "pattern": "[unclosed("
            },
            {
                "id": "custom-bank-pkg-override",
                "enabled": true,
                "priority": 10,
                "package": "com.example.bank",
                "ruleTemplate": "*",
                "sourceTypes": ["bank"],
                "eventKind": "transaction",
                "direction": "out",
                "pattern": "(?i)you spent\\s+(?P<currency>IDR)\\s*(?P<amount>[0-9.,]+)\\s+at\\s+(?P<category>[A-Za-z ]+)",
                "defaultCategory": "CustomOverride"
            }
        ]
    }"#;
    let rules = load_rules_from_strings(DEFAULT_RULES_JSON, Some(user_json));
    assert!(rules.warnings.contains(&"broken-regex-rule".to_string()));

    let salt = [9u8; 32];
    let bank_policy = policy_with_sources(
        RetentionPolicy::Transactions,
        vec![src("b1", MoneySourceType::Bank, "generic_bank")],
    );
    let n_override = make_notif(
        "com.example.bank",
        "k_ov",
        "Alert",
        "You spent IDR 120,000.00 at Groceries.",
        1_700_000_100,
    );
    let Some(ParsedMoneyOutcome::Transaction(tx_ov)) = parse_notification_for_sources(
        &rules,
        "HW1",
        &n_override,
        &bank_policy,
        1_700_000_100,
        &salt,
    ) else {
        panic!("expected override match");
    };
    // Package specificity beats generic "*" even with lower priority
    assert_eq!(tx_ov.rule_id, "custom-bank-pkg-override");

    // Now test defaults without override for all §5.4 fixtures
    let def_rules = load_rules_from_strings(DEFAULT_RULES_JSON, None);
    let fixtures = [
        (
            "Pembayaran Rp 45.000 di Makan",
            TxDirection::Out,
            4_500_000,
            None,
        ),
        (
            "Transaksi debit IDR 1.021.403,00 di Belanja",
            TxDirection::Out,
            102_140_300,
            None,
        ),
        (
            "Payment OUT Rp 245.500,00 — Card Bill",
            TxDirection::Out,
            24_550_000,
            Some(TransferHint::Payment),
        ),
        (
            "Transfer ke Virtual Account Rp 250.000",
            TxDirection::Out,
            25_000_000,
            Some(TransferHint::VirtualAccount),
        ),
        (
            "Top up e-wallet Rp 100.000",
            TxDirection::Out,
            10_000_000,
            Some(TransferHint::TopUp),
        ),
        (
            "Transfer masuk Rp 1.021.403,00",
            TxDirection::In,
            102_140_300,
            None,
        ),
        (
            "Dana masuk IDR 500,000.00",
            TxDirection::In,
            50_000_000,
            None,
        ),
    ];
    for (i, (text, exp_dir, exp_amt, exp_hint)) in fixtures.iter().enumerate() {
        let n = make_notif(
            "com.example.bank",
            &format!("fx_{i}"),
            "",
            text,
            1_700_000_200 + i as i64,
        );
        let Some(ParsedMoneyOutcome::Transaction(tx)) = parse_notification_for_sources(
            &def_rules,
            "HW1",
            &n,
            &bank_policy,
            1_700_000_200,
            &salt,
        ) else {
            panic!("fixture {i} should parse");
        };
        assert_eq!(tx.direction, *exp_dir);
        assert_eq!(tx.amount_minor, *exp_amt);
        assert_eq!(tx.transfer_hint, *exp_hint);
    }

    // Cobranded shopping app promo bleed guard + two cards separation
    let cobranded_policy = policy_with_sources(
        RetentionPolicy::Transactions,
        vec![src(
            "shop_cc",
            MoneySourceType::CreditCard,
            "cobranded_card_in_shop_app",
        )],
    );
    let promo = make_notif(
        "com.example.shop",
        "p1",
        "Flash Deal!",
        "Flash Deal! Wireless Mouse Rp 245.500,00 today only",
        1_700_000_300,
    );
    assert_eq!(
        parse_notification_for_sources(
            &def_rules,
            "HW1",
            &promo,
            &cobranded_policy,
            1_700_000_300,
            &salt
        ),
        None
    );

    let card_a = make_notif(
        "com.example.shop",
        "ca",
        "Bill Paid",
        "Credit card bill payment for card 4111-22**-****-0042 succeeded on 25 Nov",
        1_700_000_301,
    );
    let card_b = make_notif(
        "com.example.shop",
        "cb",
        "Bill Paid",
        "Credit card bill payment for card 4111-22**-****-9012 succeeded on 25 Nov",
        1_700_000_302,
    );
    let Some(ParsedMoneyOutcome::LiabilityEvent(ev_a)) = parse_notification_for_sources(
        &def_rules,
        "HW1",
        &card_a,
        &cobranded_policy,
        1_700_000_301,
        &salt,
    ) else {
        panic!("card A bill_paid expected");
    };
    let Some(ParsedMoneyOutcome::LiabilityEvent(ev_b)) = parse_notification_for_sources(
        &def_rules,
        "HW1",
        &card_b,
        &cobranded_policy,
        1_700_000_302,
        &salt,
    ) else {
        panic!("card B bill_paid expected");
    };
    assert!(ev_a.sub_account.is_some());
    assert!(ev_b.sub_account.is_some());
    assert_ne!(ev_a.sub_account, ev_b.sub_account);

    let mut vault = TransactionsVault {
        rule_salt: salt,
        liability_events: vec![ev_a, ev_b],
        ..Default::default()
    };
    let serialized = serialize_without_hashes(&vault);
    assert!(!serialized.contains("4111"));
    assert!(!serialized.contains("0042"));
    assert!(!serialized.contains("9012"));

    // Statement due fixture does not double count as spending
    let due_notif = make_notif(
        "com.example.shop",
        "due1",
        "Statement",
        "Tagihan jatuh tempo IDR 1.500.000,00",
        1_700_000_303,
    );
    let Some(ParsedMoneyOutcome::Transaction(due_tx)) = parse_notification_for_sources(
        &def_rules,
        "HW1",
        &due_notif,
        &cobranded_policy,
        1_700_000_303,
        &salt,
    ) else {
        panic!("statement due expected");
    };
    assert_eq!(due_tx.statement_due_minor, Some(150_000_000));
    assert_eq!(due_tx.amount_minor, 0);
    assert_eq!(due_tx.classification, TxClassification::Ignored);
    vault.transactions.push(due_tx);
    recompute_matches(&mut vault, 15);
    assert_eq!(
        vault.transactions[0].classification,
        TxClassification::Ignored
    );
}

#[test]
fn matcher_covers_all_12_spec_cases_plus_collapse_and_repayment_cases() {
    let base_ts = 1_700_000_000_000_i64;
    let min_ms = 60_000_i64;

    // 1. Exact match within +-15 min (bank OUT + ewallet IN) -> Transfer
    let mut v1 = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                10_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in1",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                10_000_000,
                "IDR",
                base_ts + 5 * min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v1, 15);
    assert_eq!(
        v1.transactions[0].classification,
        TxClassification::Transfer
    );
    assert_eq!(
        v1.transactions[1].classification,
        TxClassification::Transfer
    );
    assert_eq!(
        v1.transactions[0].transfer_pair_id,
        v1.transactions[1].transfer_pair_id
    );
    assert!(v1.transactions[0].transfer_pair_id.is_some());

    // 2. Outside configurable window (15m 01s at 15m -> unmatched; at 20m -> matched)
    let mut v2 = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                10_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in1",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                10_000_000,
                "IDR",
                base_ts + 15 * min_ms + 1_000,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v2, 15);
    assert_eq!(v2.transactions[0].classification, TxClassification::Normal);
    recompute_matches(&mut v2, 20);
    assert_eq!(
        v2.transactions[0].classification,
        TxClassification::Transfer
    );

    // 3. Currency mismatch -> not matched
    let mut v3 = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                10_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in1",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                10_000_000,
                "USD",
                base_ts + min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v3, 15);
    assert_eq!(v3.transactions[0].classification, TxClassification::Normal);

    // 4. Same source (package, source_id) -> not matched; distinct source_ids inside same package -> matched
    let mut v4_same = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                10_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::In,
                10_000_000,
                "IDR",
                base_ts + min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v4_same, 15);
    assert_eq!(
        v4_same.transactions[0].classification,
        TxClassification::Normal
    );

    let mut v4_diff = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                10_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in1",
                "com.example.bank",
                "b2",
                MoneySourceType::Ewallet,
                TxDirection::In,
                10_000_000,
                "IDR",
                base_ts + min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v4_diff, 15);
    assert_eq!(
        v4_diff.transactions[0].classification,
        TxClassification::Transfer
    );

    // 5. Greedy closest-time 1:1
    let mut v5 = TransactionsVault {
        transactions: vec![
            make_tx(
                "out_early",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                5_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "out_close",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                5_000_000,
                "IDR",
                base_ts + 8 * min_ms,
            ),
            make_tx(
                "in_1",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                5_000_000,
                "IDR",
                base_ts + 9 * min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v5, 15);
    assert_eq!(v5.transactions[0].classification, TxClassification::Normal);
    assert_eq!(
        v5.transactions[1].classification,
        TxClassification::Transfer
    );
    assert_eq!(
        v5.transactions[2].classification,
        TxClassification::Transfer
    );

    // 6. Equal |dt| tie-break prefers in >= out
    let mut v6 = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                5_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in_before",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                5_000_000,
                "IDR",
                base_ts - 5_000,
            ),
            make_tx(
                "in_after",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                5_000_000,
                "IDR",
                base_ts + 5_000,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v6, 15);
    assert_eq!(v6.transactions[1].classification, TxClassification::Normal);
    assert_eq!(
        v6.transactions[2].classification,
        TxClassification::Transfer
    );

    // 7. Unmatched bank OUT with VA/top-up hint -> PossibleTransfer
    let mut tx_va = make_tx(
        "out_va",
        "com.example.bank",
        "b1",
        MoneySourceType::Bank,
        TxDirection::Out,
        5_000_000,
        "IDR",
        base_ts,
    );
    tx_va.transfer_hint = Some(TransferHint::VirtualAccount);
    let mut v7 = TransactionsVault {
        transactions: vec![
            tx_va,
            make_tx(
                "out_norm",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                5_000_000,
                "IDR",
                base_ts,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v7, 15);
    assert_eq!(
        v7.transactions[0].classification,
        TxClassification::PossibleTransfer
    );
    assert_eq!(v7.transactions[1].classification, TxClassification::Normal);

    // 8. Asset OUT + amounted Liability IN -> DebtPayment + RepaymentReceived
    let mut v8 = TransactionsVault {
        transactions: vec![
            make_tx(
                "out1",
                "com.example.bank",
                "b1",
                MoneySourceType::Bank,
                TxDirection::Out,
                20_000_000,
                "IDR",
                base_ts,
            ),
            make_tx(
                "in_cc",
                "com.example.shop",
                "cc1",
                MoneySourceType::CreditCard,
                TxDirection::In,
                20_000_000,
                "IDR",
                base_ts + 2 * min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v8, 15);
    assert_eq!(
        v8.transactions[0].classification,
        TxClassification::DebtPayment
    );
    assert_eq!(
        v8.transactions[1].classification,
        TxClassification::RepaymentReceived
    );

    // 9. Manual override locks classification against re-matching
    let mut tx_locked = make_tx(
        "out1",
        "com.example.bank",
        "b1",
        MoneySourceType::Bank,
        TxDirection::Out,
        10_000_000,
        "IDR",
        base_ts,
    );
    tx_locked.manual_classification = Some(TxClassification::Normal);
    let mut v9 = TransactionsVault {
        transactions: vec![
            tx_locked,
            make_tx(
                "in1",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                10_000_000,
                "IDR",
                base_ts + min_ms,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v9, 15);
    assert_eq!(v9.transactions[0].classification, TxClassification::Normal);
    assert_eq!(v9.transactions[1].classification, TxClassification::Normal);

    // 10. Bill paid with matching bank OUT (prefers Payment hint over closer generic OUT; closest among Payment OUTs)
    let mut tx_pay_far = make_tx(
        "pay_far",
        "com.example.bank",
        "b1",
        MoneySourceType::Bank,
        TxDirection::Out,
        24_550_000,
        "IDR",
        base_ts + min_ms,
    );
    tx_pay_far.transfer_hint = Some(TransferHint::Payment);
    let mut tx_pay_close = make_tx(
        "pay_close",
        "com.example.bank",
        "b1",
        MoneySourceType::Bank,
        TxDirection::Out,
        24_550_000,
        "IDR",
        base_ts + 3 * min_ms,
    );
    tx_pay_close.transfer_hint = Some(TransferHint::Payment);
    let tx_generic_closest = make_tx(
        "gen_closest",
        "com.example.bank",
        "b1",
        MoneySourceType::Bank,
        TxDirection::Out,
        12_000_000,
        "IDR",
        base_ts + 4 * min_ms,
    );
    let mut v10 = TransactionsVault {
        transactions: vec![tx_pay_far, tx_pay_close, tx_generic_closest],
        liability_events: vec![make_bill_paid(
            "ev1",
            "com.example.shop",
            "cc1",
            MoneySourceType::CreditCard,
            Some("sa_key_a"),
            base_ts + 5 * min_ms,
        )],
        ..Default::default()
    };
    recompute_matches(&mut v10, 15);
    assert_eq!(v10.transactions[0].classification, TxClassification::Normal);
    assert_eq!(
        v10.transactions[1].classification,
        TxClassification::DebtPayment
    );
    assert_eq!(
        v10.transactions[1].linked_sub_account.as_deref(),
        Some("sa_key_a")
    );
    assert_eq!(v10.transactions[2].classification, TxClassification::Normal);
    assert_eq!(v10.liability_events[0].status, LiabilityEventStatus::Linked);
    assert_eq!(
        v10.liability_events[0].linked_tx_id.as_deref(),
        Some("pay_close")
    );
    assert_eq!(
        v10.liability_events[0].resolved_amount_minor,
        Some(24_550_000)
    );

    // 11. Bill paid with no match -> UnmatchedNeedsReview
    let mut v11 = TransactionsVault {
        transactions: vec![make_tx(
            "old_out",
            "com.example.bank",
            "b1",
            MoneySourceType::Bank,
            TxDirection::Out,
            24_550_000,
            "IDR",
            base_ts,
        )],
        liability_events: vec![make_bill_paid(
            "ev1",
            "com.example.shop",
            "cc1",
            MoneySourceType::CreditCard,
            None,
            base_ts + 25 * min_ms,
        )],
        ..Default::default()
    };
    recompute_matches(&mut v11, 15);
    assert_eq!(
        v11.liability_events[0].status,
        LiabilityEventStatus::UnmatchedNeedsReview
    );

    // 12. Precedence: Pass 1 Transfer wins over Pass 2 bill_paid
    let mut tx_both = make_tx(
        "out_both",
        "com.example.bank",
        "b1",
        MoneySourceType::Bank,
        TxDirection::Out,
        50_000_000,
        "IDR",
        base_ts,
    );
    tx_both.transfer_hint = Some(TransferHint::Payment);
    let mut v12 = TransactionsVault {
        transactions: vec![
            tx_both,
            make_tx(
                "in_ew",
                "com.example.ew",
                "e1",
                MoneySourceType::Ewallet,
                TxDirection::In,
                50_000_000,
                "IDR",
                base_ts + 2 * min_ms,
            ),
        ],
        liability_events: vec![make_bill_paid(
            "ev1",
            "com.example.shop",
            "cc1",
            MoneySourceType::CreditCard,
            None,
            base_ts + min_ms,
        )],
        ..Default::default()
    };
    recompute_matches(&mut v12, 15);
    assert_eq!(
        v12.transactions[0].classification,
        TxClassification::Transfer
    );
    assert_eq!(
        v12.transactions[1].classification,
        TxClassification::Transfer
    );
    assert_eq!(
        v12.liability_events[0].status,
        LiabilityEventStatus::UnmatchedNeedsReview
    );

    // Extra A: Bill-paid collapse (two events on same source+sub_account within +-W -> earliest kept, second duplicate & hidden)
    let mut v_col = TransactionsVault {
        liability_events: vec![
            make_bill_paid(
                "ev_late",
                "com.example.wallet",
                "pl1",
                MoneySourceType::Paylater,
                None,
                base_ts + 2 * min_ms,
            ),
            make_bill_paid(
                "ev_early",
                "com.example.wallet",
                "pl1",
                MoneySourceType::Paylater,
                None,
                base_ts,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v_col, 15);
    assert_eq!(
        v_col.liability_events[0].status,
        LiabilityEventStatus::Ignored
    );
    assert_eq!(
        v_col.liability_events[0].duplicate_of.as_deref(),
        Some("ev_early")
    );
    assert_eq!(
        v_col.liability_events[1].status,
        LiabilityEventStatus::UnmatchedNeedsReview
    );
    assert_eq!(v_col.liability_events[1].duplicate_of, None);

    // Extra B: Unpaired repayment OUT stays DebtPayment
    let mut tx_rep = make_tx(
        "rep_out",
        "com.example.wallet",
        "ew1",
        MoneySourceType::Ewallet,
        TxDirection::Out,
        15_000_000,
        "IDR",
        base_ts,
    );
    tx_rep.transfer_hint = Some(TransferHint::Repayment);
    let mut v_rep = TransactionsVault {
        transactions: vec![tx_rep],
        ..Default::default()
    };
    recompute_matches(&mut v_rep, 15);
    assert_eq!(
        v_rep.transactions[0].classification,
        TxClassification::DebtPayment
    );

    // Extra C: Shape 7 + 8 + 9 sequence -> 1 DebtPayment OUT + 1 Linked event (9 collapsed)
    let mut tx7 = make_tx(
        "s7",
        "com.example.wallet",
        "ew1",
        MoneySourceType::Ewallet,
        TxDirection::Out,
        15_000_000,
        "IDR",
        base_ts,
    );
    tx7.transfer_hint = Some(TransferHint::Repayment);
    let mut v_789 = TransactionsVault {
        transactions: vec![tx7],
        liability_events: vec![
            make_bill_paid(
                "s8",
                "com.example.wallet",
                "pl1",
                MoneySourceType::Paylater,
                None,
                base_ts + 5_000,
            ),
            make_bill_paid(
                "s9",
                "com.example.wallet",
                "pl1",
                MoneySourceType::Paylater,
                None,
                base_ts + 10_000,
            ),
        ],
        ..Default::default()
    };
    recompute_matches(&mut v_789, 15);
    assert_eq!(
        v_789.transactions[0].classification,
        TxClassification::DebtPayment
    );
    assert_eq!(
        v_789.transactions[0].linked_liability_event_id.as_deref(),
        Some("s8")
    );
    assert_eq!(
        v_789.liability_events[0].status,
        LiabilityEventStatus::Linked
    );
    assert_eq!(
        v_789.liability_events[0].linked_tx_id.as_deref(),
        Some("s7")
    );
    assert_eq!(
        v_789.liability_events[1].status,
        LiabilityEventStatus::Ignored
    );
    assert_eq!(
        v_789.liability_events[1].duplicate_of.as_deref(),
        Some("s8")
    );
}
