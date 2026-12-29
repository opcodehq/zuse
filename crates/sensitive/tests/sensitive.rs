//! What the detector must find.

mod common;

use common::{expect, mark};
use zuse_sensitive::{Kind, Lines, find};

#[test]
fn tokens_with_a_known_prefix() {
    for prefix in [
        "sk-ant-api03-",
        "sk-ant-oat01-",
        "sk-proj-",
        "sk-svcacct-",
        "sk-or-v1-",
        "sk-kimi-",
        "sk-",
        "gsk_",
        "xai-",
        "pplx-",
        "nvapi-",
        "r8_",
        "hf_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "gldt-",
        "glrt-",
        "glcbt-",
        "glptt-",
        "gloas-",
        "glagent-",
        "npm_",
        "xoxb-",
        "xoxp-",
        "xoxe-1-",
        "xoxe.xoxb-1-",
        "xoxe.xoxp-1-",
        "xapp-1-",
        "ABSK",
        "bedrock-api-key-",
        "AIza",
        "AQ.Ab",
        "ya29.",
        "GOCSPX-",
        "ops_eyJ",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "pk_live_",
        "whsec_",
    ] {
        expect(&format!("the key is «{prefix}#», keep it"));
        expect(&format!("['«{prefix}#»']"));
        // A removed line of a patch.
        expect(&format!("-«{prefix}#»"));
    }
    expect("aws configure: «AKIAIOSFODNN7EXAMPLE»");
    expect("clone https://x-access-token:«ghs_#»@github.com/o/r");
    expect("curl -d '{\"key\":\"«sk-ant-api03-ab_#-Zz»\"}'");
    expect("https://«hooks.slack.com/services/T0A1B2C3D/B0A1B2C3D/#»");
}

#[test]
fn a_token_of_several_parts_is_hidden_as_one() {
    expect("the job gets «ghs_123456_eyJ#.eyJ#.a-b_c».");
    expect("the token is «glpat-#.01.1a2b3c4d5», keep it");
    expect("signed with «whsec_#/a+b=»");
}

#[test]
fn a_token_that_breaks_off_is_hidden_from_its_first_character() {
    // Typed or streamed: the rest may still be on its way.
    expect("export KEY=«sk-ant-api03-a»");
    expect("push with «ghp_a»");
    // Shortened by whoever printed it.
    expect("using «sk-ant-api03-a1B…Qz9A» for this chat");
    expect("using «sk-proj-...Qz9A» for this chat");
    expect("using «hf_#...» for this chat");
}

#[test]
fn web_tokens_and_bearer_credentials() {
    let jwt = "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.c2lnbmF0dXJl";
    expect(&format!("rejected «{jwt}» for x"));
    expect(&format!("curl -H 'Authorization: Bearer «{jwt}»'"));
    expect("Bearer «abc.def-ghi_jkl1234567890»");
    expect("Authorization: Basic «dXNlcjpwYXNz»");
    expect("Authorization: token «abc123def456»");
    expect("{\"authorization\": \"Bearer «a1b2c3d4e5»\"}");
    // With an id in front.
    expect("Authorization: Bearer «12|#»");
    expect("curl -H 'Authorization: Key «#:#»' example.com");
}

#[test]
fn private_keys_line_by_line() {
    expect(
        "$ cat id_ed25519\n\
         -----BEGIN OPENSSH PRIVATE KEY-----\n\
         «b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW»\n\
         «QyNTUxOQAAACBv+Q9uTt/5yZ3Xk2mVd7lJ9q0h+cPq0aW1c2V4b3A9ZQ==»\n\
         -----END OPENSSH PRIVATE KEY-----\n\
         $ echo done",
    );
    expect(
        "-----BEGIN RSA PRIVATE KEY-----\n\
         Proc-Type: 4,ENCRYPTED\n\
         DEK-Info: AES-128-CBC,5C1F\n\
         \n\
         «MIIEpAIBAAKCAQEA0Z3VS5JJcds3xfn/ygWyF8PbnGy0AHB7MhgHcTz6sE2I2yPB»\n\
         «short+»",
    );
    // Inside a string, where line breaks are escaped.
    expect(
        r#"{"private_key": "-----BEGIN PRIVATE KEY-----«\nMIIEvQIBADANBgkqhkiG\n»-----END PRIVATE KEY-----\n"}"#,
    );
    expect(
        "const key = \"-----BEGIN PRIVATE KEY-----\\n\" +\n  \
         \"«MIIEvQIBADANBgkqhkiG9w0BAQEF»\\n\" +",
    );
    expect(
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\
         \n\
         «lQOYBGNxW3IBCADQ7nXq2lqk5o0yR1vUe3mXc8a9f0ZkT6iYw4sJ2hBvLpNqEoRd»\n\
         «=aB3d»\n\
         -----END PGP PRIVATE KEY BLOCK-----",
    );
}

#[test]
fn a_view_that_draws_only_some_lines_still_knows_it_is_inside_a_key() {
    let lines = [
        "-----BEGIN PRIVATE KEY-----",
        "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj",
        "MzEfYyjiWA4R4/M2bS1GB4t7NXp98C3SC6dVMvDuictGeurT8jNbvJZHtCSuYEvu",
        "-----END PRIVATE KEY-----",
        "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj",
    ];
    let below = |row: usize| {
        let mut lines_below = Lines::below(lines[..row].iter().rev());
        mark(lines[row], &lines_below.read(lines[row]))
    };
    assert_eq!(below(2), format!("«{}»", lines[2]));
    assert_eq!(below(3), lines[3]);
    assert_eq!(below(4), lines[4]);
}

#[test]
fn a_text_read_in_pieces_keeps_its_place_in_a_key() {
    let mut lines = Lines::default();
    let mut read = |text: &str| mark(text, &lines.read(text));
    let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC";
    assert_eq!(
        read(&format!("one\n-----BEGIN PRIVATE KEY-----\n{key}")),
        format!("one\n-----BEGIN PRIVATE KEY-----\n«{key}»"),
    );
    assert_eq!(
        read("short+\n-----END PRIVATE KEY-----\nshort+"),
        "«short+»\n-----END PRIVATE KEY-----\nshort+",
    );
}

#[test]
fn a_line_cut_into_rows_is_read_as_one_line() {
    let rows = ["API_KEY=a1B2c3D4", "e5F6 jane@exam", "ple.com, ok"];
    let found = Lines::default().read_rows(&rows);
    let marked: Vec<_> = rows
        .iter()
        .zip(&found)
        .map(|(row, f)| mark(row, f))
        .collect();
    assert_eq!(
        marked,
        ["API_KEY=«a1B2c3D4»", "«e5F6» «jane@exam»", "«ple.com», ok"],
    );
}

#[test]
fn values_a_name_calls_secret() {
    for line in [
        "DB_PASSWORD=«postgres»",
        "export OPENAI_API_KEY=«whatever-it-is»",
        "docker run -e API_TOKEN=«abcdef» app",
        "AWS_SECRET_ACCESS_KEY=«wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY»",
        "aws_secret_access_key = «wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY»",
        "password: «hunter2»",
        "password = «hunter2» ; comment",
        "\"password\": \"«correct-h0rse»\", \"user\": \"jane\"",
        "{\\\"password\\\": \\\"«hunter2»\\\"}",
        "login password=«hunter2» user=1",
        "GET /reset?token=«abc123»&lang=en",
        "--password=«hunter2» --user jane",
        "deploy --token «9f8e7d6c5b4a» --prod",
        "X-Api-Key: «0123456789abcdef0123456789abcdef»",
        "headers[\"X-Api-Key\"] = \"«9f8e7d6c5b4a»\"",
        "apiKey: '«a1b2c3d4e5f6»',",
        "client_secret => \"«a1b2c3d4e5f6»\"",
        "token := \"«a1b2c3d4e5f6»\"",
        "API_KEY_2=«abc»",
        "Here is my API key: «#», try it",
        "Secret access key: «wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY»",
        "FAL_KEY=«#:#»",
        "      FAL_KEY: «#»",
        "OPENAI_KEY = \"«#»\"",
        "SMTP_PASS=«hunter2»",
        "SECRET_KEY_BASE=«whatever-it-is»",
        "SECRET_KEY = '«django-insecure-a1!b2@c3%d4»'",
        "db: postgres://app:«s3cret»@db.internal:5432/app",
    ] {
        expect(line);
    }
}

#[test]
fn a_hidden_value_leaves_no_character_behind() {
    expect("password=«pässwörd1»");
    expect(r#"password: "«a1\"b2»""#);
    // An env file gives a value the rest of its line.
    expect("DB_PASSWORD=«!a&b;c(d»\n+DB_PASSWORD=«x7)K)»\n  - DB_PASSWORD=«a|b»");
    // Not through `expect`, which reads the `#` of a comment as a key.
    let commented = "DB_PASSWORD=x7)K # staging";
    let marked = mark(commented, &find(commented));
    assert_eq!(marked, "DB_PASSWORD=«x7)K» # staging");
    // Elsewhere, what sticks to a value belongs to it.
    expect("password: «Tr0ub4dor&3»");
    expect("Log in as jane, password: «Tr0ub;4dor)3», then restart.");
}

#[test]
fn a_hidden_value_leaves_the_text_around_it() {
    for line in [
        "Server=db;Password=«hunter2»;User=sa",
        "password=«hunter2»,user=jane",
        "connect(password=«hunter2»).cursor()",
        "{user: jane, password: «hunter2»}",
        "<b>password: «hunter2»</b>",
        r#""password=«hunter2»\nuser=jane""#,
        "(password: «hunter2».)",
    ] {
        expect(line);
    }
}

#[test]
fn email_addresses() {
    expect("Mail «jane.doe+news@example.co.uk».");
    expect("Jane <«jane@example.com»>, «42+jane@users.noreply.github.com»");
    expect("mailto:«jane@example.com»?subject=hi");
    expect("https://example.com/?email=«jane@example.com»");
    expect("signed in as «j•••@example.com»");
    expect("«chen@163.com»");
}

#[test]
fn ip_addresses() {
    expect("ssh deploy@«203.0.113.7» -p 2222");
    expect("Local: http://«192.168.1.20»:5173/, Remote: http://«100.96.0.2»:5173/");
    expect("inet «10.0.0.5»/24 brd «10.0.0.255»");
    expect("connect to «10.0.0.5».");
    expect("inet6 «fe80::1c2d:3eff:fe4f»/64 scope link");
    expect("http://[«2001:db8:85a3::8a2e:370:7334»]:8080/");
    expect(" 1  «192.168.1.1»  0.512 ms");
}

#[test]
fn money_amounts() {
    for line in [
        "Total cost: «$0.4213»",
        "«$1,234.50» this month, «$12.00» today",
        "Cloud is «$20»/month",
        "about «$45» so far",
        "raised «$1.2M»",
        "«€7» or «£12.50»",
        "«12.50 €», «0.42 USD», «USD 12.50»",
        "US«$5.00» each",
        "Refunds: «$(1,234.50)», «(12.50) €», («$3.75»)",
        "«-$240.00», «−£3», «$-0.12», «-12.50 EUR», from «$5.00»-«$10.00»",
        "«-$75»",
        "It changed the bill by «-$20» and «−$1.2k».",
        "The plan costs «$20», billed monthly.",
        "«€1.234,50», «12,50 €», «-0,0421 EUR», «1.234.567 €»",
        "«1 234,50 €», «12\u{202f}345,60\u{a0}€», «$100,50»",
        "Im September kosteten sie «21,52 $».",
        "«1,234.50 $», «-0.0421 $», «1 234 $»",
        "«$ 1,234.50», R«$ 1.234,50», US«$ 0.42»",
        "{\"total_cost_usd\":«0.0421»,\"turns\":3}",
    ] {
        expect(line);
    }
}

#[test]
fn matches_are_ordered_and_say_what_they_are() {
    let text = "jane@example.com paid $12.50 from 203.0.113.7 with ghp_a1B2c3D4e5F6";
    let kinds: Vec<_> = find(text).into_iter().map(|part| part.kind).collect();
    assert_eq!(
        kinds,
        [Kind::Email, Kind::Money, Kind::IpAddress, Kind::Credential]
    );
}

/// Every way to cut every line, as text arrives while it streams.
#[test]
fn any_text_is_read_without_a_panic() {
    let text = "é password=\"\\é ://:@ $ € −1 234,5 $ sk-ant-… --token \\\" ::ffff:1.2.3.4% jäne@ex.co [\"k\"]= Bearer";
    for start in (0..text.len()).filter(|at| text.is_char_boundary(*at)) {
        for end in (start..=text.len()).filter(|at| text.is_char_boundary(*at)) {
            let mut at = 0;
            for part in find(&text[start..end]) {
                assert!(part.range.start >= at && part.range.end <= end - start);
                at = part.range.end;
            }
        }
    }
}
