//! What the detector must leave alone. A wrong match hides ordinary text.

mod common;

use common::{expect, mark};
use zuse_sensitive::find;

/// Not through [`expect`], which reads the `#` of a color as a key.
fn unchanged(lines: &[&str]) {
    for line in lines {
        assert_eq!(mark(line, &find(line)), *line);
    }
}

#[test]
fn hashes_ids_and_encoded_data() {
    unchanged(&[
        "commit c68d1e3d6a4f1b2c3d4e5f60718293a4b5c6d7e8",
        "c68d1e3d6 Wake a sleeping Intern for its check-ins",
        "id 550e8400-e29b-41d4-a716-446655440000",
        "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "checksum = \"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08\"",
        "\"integrity\": \"sha512-Qk3hAcFJ2kXK9fH3yVb1m0C8mZ1nqk6cQ2o5Jm3zXv0E1o7f2hQ==\"",
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk",
        "const LOGO = \"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk\";",
        "cache_key: 9f86d081884c7d659a2feaa0c55ad015",
        "etag: \"33a64df551425fcc55e4d42a148795d9f25f89d4\"",
        "/assets/index-DkQ3f9Zx.js",
        "aa:bb:cc:dd:ee:ff",
    ]);
}

#[test]
fn a_certificate_and_a_public_key_are_not_private() {
    let body = "MIIDdzCCAl+gAwIBAgIEAgAAuTANBgkqhkiG9w0BAQUFADBaMQswCQYDVQQGEwJJ";
    expect(&format!(
        "-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----"
    ));
    expect(&format!(
        "-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----"
    ));
    expect("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl");
    // Code that names the marker goes on as it is.
    unchanged(&[
        "if text.contains(\"-----BEGIN PRIVATE KEY-----\") {\n    return;\n}",
        "rg -l 'BEGIN RSA PRIVATE KEY' .",
    ]);
}

#[test]
fn versions_numbers_times_and_colors() {
    unchanged(&[
        "zuse 0.30.1, node v22.4.1, chrome 131.0.6778.86",
        "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36",
        "AssemblyVersion(\"10.2.41.7\")",
        "OID 2.5.29.15",
        "pkg-1.2.3.4.tar.gz",
        "2026-12-28T01:59:27.123Z took 12:34:56",
        "listening on port 27664",
        "#1f6feb #fff rgb(31, 111, 235)",
        "d=\"M12 2.5a9.5 9.5 0 0 1 9.2 7.18.75.75 0 1 0 1.45-.36\"",
        "1,234 tests in 0.42s",
        "80% of 4096 tokens",
        "test result: ok. 42 passed; 0 failed",
    ]);
}

#[test]
fn addresses_that_are_the_same_everywhere() {
    unchanged(&[
        "http://127.0.0.1:5173/ and http://[::1]:5173/",
        "0.0.0.0:8080, netmask 255.255.255.0",
        "10.0.0.0/8 is a private range",
        "localhost:3000",
    ]);
}

#[test]
fn paths_and_code_that_read_as_addresses() {
    unchanged(&[
        "xs.iter().copied().fold(0.0, f32::add)",
        "use dead::beef::{cafe, f00d};",
        "a[::2], b[1::3]",
        "std::net::Ipv4Addr::LOCALHOST",
    ]);
}

#[test]
fn an_at_sign_without_a_mailbox() {
    unchanged(&[
        "git clone git@github.com:owner/repo.git",
        "Co-Authored-By: Claude <noreply@anthropic.com>",
        "npm i react@18.2.0 @types/node@20.1.0 left-pad@latest",
        "patches/left-pad@1.3.0.patch",
        "AppIcon@2x.png icon@1.5x.webp",
        "@app.route(\"/\") @Override @zusehq",
        "this@MainActivity.finish()",
        "ssh://deploy@build.example.com/repo",
        "jane@laptop:~/zuse$ ",
    ]);
}

#[test]
fn names_that_start_like_a_token() {
    unchanged(&[
        "<div class=\"sk-fading-circle sk-circle-bounce-delay-12\">",
        "npm_config_registry npm_lifecycle_event",
        "from huggingface_hub import hf_hub_download",
        "alter table orders add constraint pk_test_orders_customers primary key (id)",
        "keys start with sk-ant-... or ghp_",
        "task-runner-for-everything-1234567890abcdef",
        "https://github.com/xai-org/grok-1",
        "let AKIA_LIKE = 1",
        "GTK_MODULES=xapp-gtk3-module",
        "cargo add nvapi-sys",
        "post to https://hooks.slack.com/services/",
    ]);
}

#[test]
fn code_next_to_a_secret_name() {
    unchanged(&[
        "password: String,",
        "password?: string;",
        "password: String?,",
        "pub token: Option<String>,",
        "token: &'a str,",
        "secret: [u8; 32],",
        "token: uint256",
        "password: Uint8Array,",
        "signing_key: Ed25519PrivateKey",
        "token: Token2022,",
        "username: *const c_char, password: *mut c_char",
        "const token = await getToken();",
        "let token = tokens[0];",
        "token = self.token2",
        "password=form.password1.data",
        "apiKey: process.env.OPENAI_API_KEY,",
        "api_key = os.environ[\"OPENAI_API_KEY\"]",
        "connect(token=token, password=password)",
        "if token == \"abc123def456\" {",
        "match token { Token::Plus => 1 }",
        "secret = secret2",
        "TOKEN=get_token()",
        "TOKEN=args[0]",
        "RENDER_PASS: RenderPass, render_pass: pass_2",
        "key_base: usize",
    ]);
}

#[test]
fn values_that_stand_for_a_secret() {
    unchanged(&[
        "TOKEN=$TOKEN",
        "TOKEN=\"${GITHUB_TOKEN}\"",
        "TOKEN=$(gh auth token)",
        "token: ${{ secrets.GITHUB_TOKEN }}",
        "api_key: <your key>",
        "API_KEY=your-api-key-here",
        "password: ********",
        "password: xxxxxxxx",
        "Authorization: Bearer $TOKEN",
        "Authorization: Bearer YOUR_API_KEY",
        "SECRET=op://vault/item/field",
        "API_KEY='op://Work/Example 2/credential'",
        "Authorization: Bearer op://Work/Example2/credential",
        "From 1Password: op://Work/Example 2/credential",
        "GOOGLE_APPLICATION_CREDENTIALS=/path/to/service-account.json",
        "${TOKEN:?set a token first}",
        "STRIPE_SECRET_KEY=sk_live_...",
        "set API_KEY=abc... first",
    ]);
}

#[test]
fn a_secret_name_with_an_ordinary_value() {
    unchanged(&[
        "max_tokens: 4096, input_tokens: 12034",
        "MAX_TOKEN=4096",
        "\"token\": null, \"password\": true",
        "password: \"Password\"",
        "After `DB_PASSWORD=`, any word is hidden",
        "body = 'password='+pw1+'&user=jane'",
        "\"password\": \"Must be at least 8 characters\"",
        "token: \"color.background.150\"",
        "{ token: \"comment.line\", foreground: \"5c6370\" }",
        "eos_token: \"<|end_of_text|>\"",
        "\"output_cost_per_token\": 3.9998000000000007e-7",
        "secret: my-tls-secret",
        "The secret: be kind.",
        "Password: required",
        "PWD=/home/jane/project",
        "primary_key: 1234567890abcdef, public_key: 1234567890abcdef",
        "<li key={item.id}>",
        "key: \"9f8e7d6c5b4a\"",
        "The cache key: 9f8e7d6c5b4a",
        "CACHE_KEY=linux-v2 SORT_KEY=created_at",
        "PUBLIC_KEY=1234567890abcdef",
        "VK_PAD_A: XINPUT_VIRTUAL_KEY = 22528u16;",
        "\"authorization\": \"https://auth0.example.com/oauth2/authorize\"",
        "keyboard: us, monkey: 1a2b3c4d5e",
    ]);
}

#[test]
fn dollar_signs_that_are_not_money() {
    unchanged(&[
        "echo $1 $2 ${10}",
        "awk '{print $1, $10}'",
        "s/(a)(b)/$2$1/",
        "SELECT * FROM t WHERE id = $1 AND org = $12",
        "CASE WHEN $16 THEN 1 END",
        "values.map { Cell(x: $0.0, y: $0.1) }",
        "shrl $16, %eax",
        "$PATH $(pwd) $HOME/bin",
        "$(call copy,$(1),$(12))",
        "substr($1,10) - x-$2 $-1",
        "cp report-$10.txt; set -- -$1; $10 -$20",
        "$ 100",
        "~/ubuntu/22.04 $ ls",
        "VALUES ($10, $11, now())",
        "$10,",
        "seq 0 0.25 $MAX",
        "sleep 100 $",
        "$ 7z x reports.7z",
        "seq $1 100 | sed -n 1,10 $FILE",
        "[a-z]{2,10}$ and 1,2,3",
        "cost`$` and a$b$c",
        "INS_$7B",
    ]);
}
