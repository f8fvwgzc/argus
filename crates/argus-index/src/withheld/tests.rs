use super::*;

/// What is shown of a file, with `…` in the place of every value that is not.
fn shown(path: &str, text: &str) -> String {
    let shown = withhold(path, text).into_owned();
    let lines = |text: &str| text.matches('\n').count();
    assert_eq!(lines(&shown), lines(text), "a line stays a line in {path}");
    assert_eq!(withhold(path, &shown), shown, "a second time changes nothing in {path}");
    shown.replace(NOT_SHOWN, "…")
}

fn stays(path: &str, text: &str) {
    assert_eq!(shown(path, text), text, "{path}");
}

#[test]
fn the_settings_of_an_installation_show_their_keys_but_no_text() {
    let yaml = "\
# The shop
spring:
  application:
    name: shop
  datasource:
    url: jdbc:postgresql://db.internal:5432/shop
    username: ${DB_USER:tester}
    password: ${DB_PASSWORD}
  jpa:
    show-sql: false
server:
  port: 8080
  servlet:
    context-path: /shop
logging.level.root: INFO
shop:
  timeout: 30s
  version: 1.4.2
  mail: { host: smtp.internal, port: 25, from: \"tester@shop.test\" }
  regions:
    - north
    - 12
";
    let expected = "\
# The shop
spring:
  application:
    name: …
  datasource:
    url: …
    username: ${DB_USER:…}
    password: ${DB_PASSWORD}
  jpa:
    show-sql: false
server:
  port: 8080
  servlet:
    context-path: /shop
logging.level.root: INFO
shop:
  timeout: 30s
  version: 1.4.2
  mail: { host: …, port: 25, from: \"…\" }
  regions:
    - …
    - 12
";
    for path in [
        "src/main/resources/application.yml",
        "application-prod.yaml",
        "charts/shop/values-prod.yaml",
    ] {
        assert_eq!(shown(path, yaml), expected, "{path}");
    }
    // What a chart ships is the same for everybody.
    let chart = "image:\n  repository: ghcr.io/shop/api\n  tag: cpu-1.8.3\ningress:\n  className: nginx\nauth:\n  \
                 password: hunter2\n";
    assert_eq!(shown("charts/shop/values.yaml", chart), chart.replace("hunter2", "…"));

    let json = "{ \"Logging\": { \"LogLevel\": { \"Default\": \"Information\" } },\n  \"Shop\": { \"Owner\": \"tester\", \"Retries\": 3 } }\n";
    assert_eq!(
        shown("api/appsettings.Development.json", json),
        "{ \"Logging\": { \"LogLevel\": { \"Default\": \"Information\" } },\n  \"Shop\": { \"Owner\": \"…\", \"Retries\": 3 } }\n"
    );
    assert_eq!(
        shown(
            ".env.production",
            "# the shop\nexport OWNER=tester\nPORT=8080\nNAME=\"two\nlines\"\nDEBUG=true\n"
        ),
        "# the shop\nexport OWNER=…\nPORT=8080\nNAME=\"…\n\"\nDEBUG=true\n"
    );
    assert_eq!(
        shown(
            "application.properties",
            "app.owner=tester\nserver.port=8080\napp.text = one \\\n  two\n"
        ),
        "app.owner=…\nserver.port=8080\napp.text = …\n\n"
    );
    assert_eq!(shown("deploy/secrets/db_password.txt", "hunter2\n"), "…\n");
    assert_eq!(shown("home/.netrc", "machine shop login dev password hunter2\n"), "…\n");
}

#[test]
fn an_example_of_such_settings_shows_what_is_no_secret() {
    let text = "OWNER=tester\nDB_PASSWORD=hunter2\n";
    assert_eq!(shown(".env.example", text), "OWNER=tester\nDB_PASSWORD=…\n");
    // Without it the place of a value would look like one.
    for place in [
        "change-me",
        "CHANGEME",
        "your-api-key-here",
        "sk-xxxxxxxx",
        "sk-xxx",
        "my-secret-key",
    ] {
        stays(".env.example", &format!("API_KEY={place}\n"));
    }
    assert_eq!(shown(".env.example", "API_KEY=my-hunter\n"), "API_KEY=…\n");
    assert_eq!(shown("application.yml.dist", "owner: tester\n"), "owner: tester\n");
    assert_eq!(shown("application.yml.bak", "owner: tester\n"), "owner: …\n");
}

#[test]
fn a_file_of_services_stays_readable() {
    let text = "\
services:
  db:
    image: postgres:16-alpine
    environment:
      - POSTGRES_USER=shop
      - POSTGRES_PASSWORD=hunter2
    environment_file: [.env]
    ports: [\"5432:5432\"]
    command: postgres -c max_connections=200
    secrets: [db_password]
  api:
    build: { context: ., dockerfile: api/Dockerfile }
    environment:
      DATABASE_URL: postgres://shop:hunter2@db:5432/shop?sslmode=disable
      SMTP_PASS: \"hunter2\"
      LOG_LEVEL: debug
      FEATURE_NEW_CHECKOUT: \"true\"
      API_TOKEN: ${API_TOKEN:?set it first}
    command: [\"serve\", \"--api-key\", \"hunter2\", \"--port\", \"80\"]
    depends_on: [db]
secrets:
  db_password:
    file: ./secrets/db_password.txt
";
    let expected = text
        .replace("PASSWORD=hunter2", "PASSWORD=…")
        .replace(":hunter2@", ":…@")
        .replace("\"hunter2\"", "\"…\"");
    assert_eq!(shown("docker-compose.yml", text), expected);
}

#[test]
fn a_workflow_stays_readable() {
    let text = "\
on: { push: { branches: [main] } }
permissions: { id-token: write, contents: read }
jobs:
  secret-scan:
    runs-on: ubuntu-latest
    timeout-minutes: 10
    steps:
      - uses: actions/checkout@v4
        with:
          token: ${{ secrets.GITHUB_TOKEN }}
          key: cargo-${{ hashFiles('Cargo.lock') }}
      - name: Log in
        env:
          NODE_AUTH_TOKEN: hunter2
        run: |
          docker login -u dev -p hunter2 ghcr.io
          curl -u dev:hunter2 -H \"Authorization: Bearer $TOKEN\" https://api.shop.test
          docker run -p 8080:80 -u 1000:1000 shop
          export DB_PASSWORD=hunter2 RETRIES=3
          TOKEN=$(shop token --minutes 5)
          mysql -uroot -phunter2 shop < init.sql
";
    let expected = text
        .replace("TOKEN: hunter2", "TOKEN: …")
        .replace("-p hunter2", "-p …")
        .replace("-phunter2", "-p…")
        .replace("dev:hunter2", "dev:…")
        .replace("PASSWORD=hunter2 RETRIES=3", "PASSWORD=… RETRIES=3");
    assert_eq!(shown(".github/workflows/ci.yml", text), expected);
}

#[test]
fn a_secret_of_kubernetes_shows_its_keys_only() {
    let text = "\
apiVersion: v1
kind: Secret
metadata:
  name: shop-secret
  labels: { app: shop }
type: Opaque
data:
  url: cG9zdGdyZXM=
stringData:
  host: db.internal
  notes: |
    first line
    second line
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: shop
data:
  host: db.internal
  application.yml: |
    owner: tester
    port: 8080
  notes.txt: |
    hello: dev
    db_password: hunter2
";
    let expected = text
        .replace("cG9zdGdyZXM=", "…")
        .replacen("db.internal", "…", 1)
        .replace("    first line\n    second line", "    …\n")
        .replace("owner: tester", "owner: …")
        .replace("hunter2", "…");
    assert_eq!(shown("k8s/shop.yaml", text), expected);
    assert_eq!(shown("k8s/secret.yaml", text), expected);

    let text = "\
kind: Deployment
spec:
  env:
    - name: DB_PASSWORD
      value: hunter2
    - value: hunter2
      name: API_KEY
    - name: LOG_LEVEL
      value: debug
    - name: DB_TOKEN
      valueFrom: { secretKeyRef: { name: shop-secret, key: db-token } }
";
    let expected = text.replace("hunter2", "…");
    assert_eq!(shown("k8s/deployment.yaml", text), expected);
}

/// Of each setting the key, the value, and whether the value is shown.
#[test]
fn the_name_of_a_key_says_whether_its_value_is_a_secret() {
    let table = [
        ("password", "hunter2", false),
        ("password", "correct horse battery", false),
        ("db_pass", "hunter", false),
        ("clientSecret", "words-only", false),
        ("client-secret", "12345678", false),
        ("AWS_SECRET_ACCESS_KEY", "abc", false),
        ("signing_key", "words-only", false),
        ("stripe_key", "a1b2c3d4", false),
        ("access_token", "hunter", false),
        ("spring.datasource.password", "hunter2", false),
        ("connectionString", "Server=db;User=dev", false),
        ("webhook_url", "https://chat.test/hooks/T024BE7LD/B0A1C2", false),
        ("auth", "dev:hunter", false),
        // A secret that is written elsewhere
        ("password", "${DB_PASSWORD}", true),
        ("password", "$DB_PASSWORD", true),
        ("password", "{{ .Values.password }}", true),
        ("password", "<your password>", true),
        ("password", "/run/secrets/db_password", true),
        ("password", "vault:shop/db#password", true),
        ("password", "", true),
        ("api_key", "process.env.API_KEY", true),
        ("password_env", "DB_PASSWORD", true),
        ("secretName", "shop-secret", true),
        ("secret_key_ref", "shop-key", true),
        // What is about a secret and is none
        ("token_url", "https://login.shop.test/token", true),
        ("token_type", "bearer", true),
        ("password_min_length", "12", true),
        ("require_password", "true", true),
        ("max_tokens", "4096", true),
        ("tokens", "4096", true),
        ("tokenizer", "cl100k_base", true),
        ("auth", "oauth2", true),
        ("pass", "true", true),
        ("first_pass", "fast", true),
        // Keys that are none of a door
        ("primary_key", "order_id", true),
        ("key", "order-id", true),
        ("sort_key", "created_at", true),
        ("shortcut_key", "ctrl+k", true),
        ("pin", "17", true),
        // Everything else
        ("image", "postgres:16", true),
        ("commit", "0123456789abcdef0123456789abcdef01234567", true),
        ("host", "db.internal", true),
        ("table", "customer_orders", true),
        ("id", "9hK2mVt9LpW4cZb48XsQ7xR2mVt9", false),
    ];
    for (key, value, is_shown) in table {
        let value_shown = if is_shown { value } else { "…" };
        let host = "https://chat.test/";
        let value_shown = match value.starts_with(host) {
            true => format!("{host}{value_shown}"),
            false => value_shown.to_string(),
        };
        let forms = [
            (
                "config/shop.yaml",
                format!("{key}: \"{value}\"\n"),
                format!("{key}: \"{value_shown}\"\n"),
            ),
            (
                "config/shop.toml",
                format!("\"{key}\" = '{value}'\n"),
                format!("\"{key}\" = '{value_shown}'\n"),
            ),
            (
                "config/shop.json",
                format!("{{\"{key}\": \"{value}\"}}"),
                format!("{{\"{key}\": \"{value_shown}\"}}"),
            ),
            (
                "config/shop.properties",
                format!("{key}={value}\n"),
                format!("{key}={value_shown}\n"),
            ),
        ];
        for (path, text, expected) in forms {
            assert_eq!(shown(path, &text), expected, "{key} in {path}");
        }
    }
}

#[test]
fn passwords_can_be_named_in_one_word() {
    for key in ["dbpass", "rootpw", "bindpw", "smtppass", "mysqlpw", "userpwd", "BINDPW"] {
        assert_eq!(shown("shop.yaml", &format!("{key}: hunter2\n")), format!("{key}: …\n"));
    }
    stays("shop.yaml", "bypass: hunter2\ncompass: north2east\n");
    stays(
        "tokenizer_config.json",
        "{ \"pad_token\": \"[PAD]\", \"stop_tokens\": [\"alpha\"] }\n",
    );
}

#[test]
fn what_went_well_is_no_password() {
    let text = "pass:\n  - all three tests are green\nfail:\n  - one of them is red\n";
    stays("rubric.yaml", text);
    stays("rubric.yaml", "pass: all three tests are green\n");
    assert_eq!(
        shown("mail.yaml", "user: shop\npass: rosegarden\n"),
        "user: shop\npass: …\n"
    );
}

#[test]
fn a_block_belongs_to_the_name_beside_it() {
    let text = "\
env:
  - name: DB_PASSWORD
    value: >-
      hunter2
  - value: |
      hunter3
    name: API_TOKEN
  - name: GREETING
    value: |
      Good morning
";
    let expected = text.replace("hunter2", "…").replace("hunter3", "…");
    assert_eq!(shown("k8s/deploy.yaml", text), expected);
}

#[test]
fn the_name_of_a_section_counts() {
    let ini = "[shop]\nowner = tester\n[tokens]\ngithub = hunter2\n[mail]\nhost = smtp\n";
    assert_eq!(shown("shop.ini", ini), ini.replace("hunter2", "…"));
    let terraform = "\
variable \"tokens\" {
  default = [
    \"hunter2\",
  ]
}
variable \"region\" {
  default = \"eu-north-1\"
}
locals {
  secrets = {
    sendgrid = \"hunter3\"
  }
  names = {
    api = \"shop\"
  }
}
";
    let expected = terraform.replace("hunter2", "…").replace("hunter3", "…");
    assert_eq!(shown("main.tf", terraform), expected);
    // A test of a script is no section.
    stays("deploy.envrc.txt", "[ -f token ]\nname = tester\n");
}

#[test]
fn a_value_in_braces_can_go_over_lines() {
    assert_eq!(
        shown(
            "flow.yaml",
            "service: {port: 80, secret_key: hunter2\n  hunter3, region: eu}\n"
        ),
        "service: {port: 80, secret_key: …\n, region: eu}\n"
    );
}

#[test]
fn an_option_is_a_password_only_behind_its_command() {
    stays("Dockerfile", "RUN date -u +%Y-%m-%dT%H:%M:%SZ > /built\n");
    stays("compose.yaml", "command: docker run --user app:app shop\n");
    assert_eq!(
        shown("run.yaml", "command: curl -u shop:hunter2 http://db/health\n"),
        "command: curl -u shop:… http://db/health\n"
    );
    // Over several lines, and behind signs that end no command.
    for command in [
        "|\n  curl https://shop.test/v1 \\\n    -u shop:hunter2\n",
        "|\n  curl https://shop.test/v1 \\\r\n    -u shop:hunter2\n",
        ">-\n  curl --fail\n  https://shop.test/v1\n  --user shop:hunter2\n",
        "|\n  mysql -h db -u root \\\n    -phunter2 shop\n",
        "curl -H 'Accept: text/html; q=1' https://shop.test/v1?page=1&size=20 -u shop:hunter2\n",
        "date -u +%H:%M:%S; curl -d 'a | b' -u shop:hunter2 https://shop.test/v1\n",
        "[\"CMD\", \"curl\", \"-f\", \"-u\", \"shop:hunter2\", \"http://localhost:9200\"]\n",
        "\n  - curl\n  - -u\n  - shop:hunter2\n",
        "[CMD, mysqladmin, ping, -phunter2]\n",
    ] {
        let text = format!("run: {command}");
        assert_eq!(shown("run.yaml", &text), text.replace("hunter2", "…"));
    }
    for command in [
        "curl https://shop.test/v1; date -u +%H:%M:%S",
        "curl https://shop.test/v1 && docker run --user app:app shop",
        "curl https://shop.test/v1 | docker run -i --user app:app shop",
        "|\n  curl https://shop.test/v1  # don't stop\n  docker run --user app:app shop",
        "curl https://shop.test/v1\n- run: docker run --user app:app shop",
    ] {
        stays("run.yaml", &format!("run: {command}\n"));
    }
}

#[test]
fn what_is_below_a_secret_is_a_part_of_it() {
    let text = "\
credentials:
  type: service_account
  owner: dev
  file: account.json
  list: [one, two]
tokens:
  color: { primary: blue }
  limit: 5
owner: dev
";
    let expected = "\
credentials:
  type: service_account
  owner: …
  file: account.json
  list: [\"…\", …]
";
    // In a list without quotes each entry goes for itself.
    let shown_text = shown("config/shop.yaml", text);
    assert!(
        shown_text.starts_with(&expected.replace("[\"…\", …]", "[…, …]")),
        "{shown_text}"
    );
    assert!(shown_text.ends_with("owner: dev\n"), "{shown_text}");
    assert_eq!(
        shown(
            "config/shop.toml",
            "[credentials]\nowner = \"dev\"\n[shop]\nowner = \"dev\"\n"
        ),
        "[credentials]\nowner = \"…\"\n[shop]\nowner = \"dev\"\n"
    );
}

#[test]
fn a_text_over_many_lines_goes_as_a_whole() {
    let text = "\
password: |
  first line

  second: line
port: 80
notes: >-
  All of this
  can be read.
secret: 'one
  two'
token: one
  two
last: dev
";
    let expected = "\
password: |
  …


port: 80
notes: >-
  All of this
  can be read.
secret: '…
'
token: …

last: dev
";
    assert_eq!(shown("config/shop.yaml", text), expected);
    assert_eq!(
        shown("shop.toml", "secret = \"\"\"\none\ntwo\"\"\"\nport = 80\n"),
        "secret = \"\"\"\n…\n\"\"\"\nport = 80\n"
    );
}

#[test]
fn names_of_packages_scripts_jobs_and_types_say_nothing_about_their_values() {
    stays(
        "package.json",
        "\
{
  \"name\": \"shop\", \"version\": \"1.2.3\",
  \"scripts\": { \"token\": \"node make-token.js\", \"secret-scan\": \"gitleaks detect\", \"dev\": \"PORT=3000 vite\" },
  \"dependencies\": { \"jsonwebtoken\": \"^9.0.0\", \"password-hash\": \"github:shop/password-hash\" },
  \"exports\": { \"./token\": \"./dist/token.js\" }
}
",
    );
    assert_eq!(
        shown(
            "package.json",
            "{\"scripts\": {\"dev\": \"API_KEY=hunter2 vite --port 80\"}}"
        ),
        "{\"scripts\": {\"dev\": \"API_KEY=… vite --port 80\"}}"
    );
    stays(
        "api/openapi.yaml",
        "\
components:
  schemas:
    TokenPair:
      type: object
      required: [access_token]
      properties:
        access_token: { type: string, description: The token of a session. }
        password: { type: string, format: password, minLength: 12 }
",
    );
    stays(
        "locales/en.json",
        "{\"password\": \"Your password\", \"token\": {\"hint\": \"Six digits\"}}",
    );
    stays(
        "shop.schema.json",
        "{\"password\": {\"default\": \"none\", \"title\": \"Password of the shop\"}}",
    );
    stays("Cargo.toml", "[package]\nname = \"secrets\"\n[dependencies]\nsecrecy = \"0.8\"\n[features]\ntoken = [\"dep:jsonwebtoken\"]\n");
}

#[test]
fn a_variable_shows_its_name_but_no_value_that_stands_in_for_it() {
    let table = [
        ("password: ${DB_PASSWORD:-hunter2}", "password: ${DB_PASSWORD:-…}"),
        (
            "auth: ${DB_USER:-dev}/${DB_PASSWORD:-hunter}",
            "auth: ${DB_USER:-dev}/${DB_PASSWORD:-…}",
        ),
        ("port: ${PORT:-8080}", "port: ${PORT:-8080}"),
        ("level: ${LOG_LEVEL:-info}", "level: ${LOG_LEVEL:-info}"),
        (
            "url: redis://:${REDIS_PASSWORD:-hunter2}@db",
            "url: redis://:${REDIS_PASSWORD:-…}@db",
        ),
        (
            "password: {{ .Values.pw | default \"hunter2\" }}",
            "password: {{ .Values.pw | default \"…\" }}",
        ),
        (
            "token: ${{ secrets.TOKEN || 'hunter2' }}",
            "token: ${{ secrets.TOKEN || '…' }}",
        ),
        ("run: serve --password ${PASSWORD}", "run: serve --password ${PASSWORD}"),
        ("password: pre-${ENVIRONMENT}", "password: …${ENVIRONMENT}"),
    ];
    for (text, expected) in table {
        assert_eq!(shown("config/shop.yaml", text), expected);
    }
}

#[test]
fn of_an_address_only_the_password_is_left_out() {
    let table = [
        (
            "url: https://dev:hunter2@shop.test/a?b=c",
            "url: https://dev:…@shop.test/a?b=c",
        ),
        ("url: https://dev@shop.test/a", "url: https://dev@shop.test/a"),
        ("url: https://a1b2c3d4e5f6@shop.test/a", "url: https://…@shop.test/a"),
        ("url: http://shop.test:8080/@dev/a", "url: http://shop.test:8080/@dev/a"),
        (
            "url: jdbc:h2:mem?user=dev&password=hunter2",
            "url: jdbc:h2:mem?user=dev&password=…",
        ),
        (
            "url: https://shop.test/a?access_token=hunter2&b=c",
            "url: https://shop.test/a?access_token=…&b=c",
        ),
        (
            "db: Server=db;User Id=dev;Password=hunter2;Pool=5",
            "db: Server=db;User Id=dev;Password=…;Pool=5",
        ),
    ];
    for (text, expected) in table {
        assert_eq!(shown("config/shop.yaml", text), expected);
    }
}

#[test]
fn files_of_lines_and_of_tags_are_read_too() {
    let table = [
        ("redis.conf", "port 6379\nrequirepass hunter2\n", "port 6379\nrequirepass …\n"),
        (
            "nginx.conf",
            "proxy_pass http://api:80;\nfastcgi_pass php:9000;\nproxy_set_header X-Api-Key hunter2;\nssl_certificate_key /etc/shop.key;\n",
            "proxy_pass http://api:80;\nfastcgi_pass php:9000;\nproxy_set_header X-Api-Key …;\nssl_certificate_key /etc/shop.key;\n",
        ),
        (
            "hosts.ini",
            "[web]\nweb1 ansible_user=dev ansible_become_pass=hunter\n",
            "[web]\nweb1 ansible_user=dev ansible_become_pass=…\n",
        ),
        (
            ".npmrc",
            "//npm.shop.test/:_authToken=hunter2\nregistry=https://npm.shop.test\n",
            "//npm.shop.test/:_authToken=…\nregistry=https://npm.shop.test\n",
        ),
        (
            "main.tf",
            "variable \"db_password\" {\n  default = \"hunter2\"\n}\nregion = \"eu-west-1\"\npassword = var.db_password\n",
            "variable \"db_password\" {\n  default = \"…\"\n}\nregion = \"eu-west-1\"\npassword = var.db_password\n",
        ),
        (
            "Dockerfile",
            "FROM node:22\nENV API_KEY hunter2\nENV API_TOKEN=hunter2 PORT=80\nARG VERSION=1.2.3\nRUN npm ci\n",
            "FROM node:22\nENV API_KEY …\nENV API_TOKEN=… PORT=80\nARG VERSION=1.2.3\nRUN npm ci\n",
        ),
        (
            "build.gradle",
            "storePassword 'hunter2'\nkeyAlias 'shop'\n",
            "storePassword '…'\nkeyAlias 'shop'\n",
        ),
        (
            "pom.xml",
            "<version>1.2.3</version>\n<password>\n  hunter2\n</password>\n<db.password>hunter2</db.password>\n",
            "<version>1.2.3</version>\n<password>\n  …\n</password>\n<db.password>…</db.password>\n",
        ),
        (
            "web.config",
            "<add key=\"ApiKey\" value=\"hunter2\" /><add key=\"PageSize\" value=\"20\" />",
            "<add key=\"ApiKey\" value=\"…\" /><add key=\"PageSize\" value=\"20\" />",
        ),
        (
            "init.sql",
            "CREATE USER shop PASSWORD 'hunter2';\nCREATE TABLE users (password text DEFAULT 'none');\n",
            "CREATE USER shop PASSWORD '…';\nCREATE TABLE users (password text DEFAULT 'none');\n",
        ),
        (
            "schema.prisma",
            "url = \"postgresql://dev:hunter2@localhost/shop\"\nmodel User { password String }\n",
            "url = \"postgresql://dev:…@localhost/shop\"\nmodel User { password String }\n",
        ),
        ("api.graphql", "type User { password: String! }\n", "type User { password: String! }\n"),
        ("id_rsa", "abc\ndef\n", "…\n\n"),
    ];
    for (path, text, expected) in table {
        assert_eq!(shown(path, text), expected, "{path}");
    }
}

#[test]
fn a_setting_that_was_taken_out_is_still_a_secret() {
    assert_eq!(
        shown(
            "config/shop.yaml",
            "# password: hunter2\n#  Password: at least 12 letters\nport: 80 # api_key=hunter2\n# token: a text you get from the shop\n"
        ),
        "# password: …\n#  Password: at least 12 letters\nport: 80 # api_key=…\n# token: a text you get from the shop\n"
    );
}

/// Written in two parts, so that no one takes this file for a leak.
fn key_of_a_service() -> String {
    ["sk_", "live_9hK2mVt9LpW4cZb48XsQ7xR2"].concat()
}

#[test]
fn a_key_that_is_written_in_code_is_left_out() {
    let key = key_of_a_service();
    let code = |key: &str| format!("export const charge = () => pay(\"{key}\", 5);\n");
    assert_eq!(shown("web/pay.ts", &code(&key)), code("…"));
    assert_eq!(shown("README.md", &format!("Use `{key}`.\n")), "Use `…`.\n");
    let private = "a = '''-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0B\n-----END PRIVATE KEY-----'''\n";
    assert_eq!(
        shown("tests/keys.py", private),
        "a = '''-----BEGIN PRIVATE KEY-----…\n\n-----END PRIVATE KEY-----'''\n"
    );
}

#[test]
fn a_long_token_is_a_key_and_a_longer_run_is_not_read_to_its_end() {
    // Some services give tokens of several thousand letters.
    let token = "aB3dE5gH7k".repeat(800);
    let code = |key: &str| format!("const token = \"{key}\";\n");
    assert_eq!(shown("web/a.ts", &code(&format!("sk-ant-{token}"))), code("…"));
    // In a longer run a key could begin at a thousand places. From each of them only so much is
    // read as the longest key has, and after a few of them all that was read is left out.
    let part = "sk-ant-aB3dE5gH7k-";
    let found = shapes::known_keys(&part.repeat(1_000));
    let starts: Vec<usize> = found.iter().map(|key| key.start / part.len()).collect();
    assert_eq!(starts, [3, 893]);
    assert_eq!(found[1].end, 1_000 * part.len() - 1);
}

#[test]
fn a_public_key_may_be_known() {
    let line = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE";
    stays(
        "keys.rs",
        &format!("-----BEGIN PUBLIC KEY-----\n{line}\n-----END PUBLIC KEY-----\n"),
    );
}

#[test]
fn of_a_key_without_an_end_only_its_own_lines_are_left_out() {
    let start = "-----BEGIN PRIVATE KEY-----";
    let made_up = |key: &str| {
        format!(
            "func TestKey() {{\n\tfind(\"{start}{key}\" +\n\t\tstrings.Repeat(\"x\", 9))\n}}\n\nfunc After() {{}}\n"
        )
    };
    assert_eq!(
        shown("redact/payload_test.go", &made_up(" aaaaaaaaaaaaaaaaaaaa ")),
        made_up("… ")
    );
    let cut_off = format!("{start}\nMIIEvQIBADANBgkqhkiG9w0B\nAQEFAASCBKcwggSjAgEAAoIB\n\nThe rest is lost.\n");
    let left = format!("{start}…\n\n\n\nThe rest is lost.\n");
    assert_eq!(shown("docs/keys.md", &cut_off), left);
    // The end of the second key is not the one of the first.
    let two = |first: &str, second: &str| {
        format!("first = \"{start}{first}\"\n\ndef between():\n    pass\n\nsecond = \"\"\"{start}{second}\n-----END PRIVATE KEY-----\"\"\"\n")
    };
    assert_eq!(
        shown(
            "tests/keys.py",
            &two(" aaaaaaaaaaaaaaaaaaaa", "\nMIIEvQIBADANBgkqhkiG9w0B\nAQ==")
        ),
        two("…", "…\n\n")
    );
}

#[test]
fn code_that_is_about_secrets_stays_as_it_is() {
    stays(
        "src/auth.py",
        "\
PASSWORD = \"hunter2\"
api_key = os.environ[\"API_KEY\"]
if token.startswith(\"sk_live_\") or \"-----BEGIN PRIVATE KEY-----\" in text:
    raise ValueError(f\"no token for {user.password}\")
EXAMPLE = \"sk_live_your_key_goes_here_123\"
",
    );
    stays(
        "src/auth.rs",
        "struct Login { password: String, token: Option<String> }\n",
    );
    stays("docs/setup.md", "Set `API_KEY=abc` and `password: hunter2`.\n");
    stays(
        "Cargo.lock",
        "checksum = \"9hK2mVt9LpW4cZb48XsQ7xR2mVt9LpW4cZb48XsQ7xR2mVt9\"\n",
    );
}

#[test]
fn a_file_that_is_cut_off_shows_no_more_than_a_whole_one() {
    let files = [
        (
            "config/shop.yaml",
            "a: {password: 'hunter2', b: [1, \"${X:-y}\"]}\npassword: |\n  hunter2\n- --token\n- hunter2\ntoken: \"hunter2\"\n# über: ä\n",
        ),
        (
            "shop.toml",
            "[a.\"b.c\"]\npassword = '''\nhunter2'''\nlist = [\n  { token = \"hunter2\" },\n]\n[[x]]\n",
        ),
        (
            "shop.json",
            "{\"a\": [{\"password\": \"hunter2\"}, /* b */ {\"token\": [\"hunter2\", 1]}], \"ü\": null}\n",
        ),
        (".env", "A=\"hunter2\nhunter2\"\nexport B='hunter2'\nC=hunter2 \\\n hunter2\n"),
        ("shop.xml", "<a><password>hunter2</password><add key=\"token\" value=\"hunter2\"/></a>\n"),
        ("shop.conf", "requirepass hunter2\nurl https://dev:hunter2@shop.test\n"),
    ];
    for (path, text) in files {
        for cut in (0..=text.len()).filter(|cut| text.is_char_boundary(*cut)) {
            let head = shown(path, &text[..cut]);
            shown(path, &text[cut..]);
            // A tag and an address say at their end what was in them.
            let is_open = matches!(path, "shop.xml" | "shop.conf");
            assert!(is_open || !head.contains("hunt"), "{path} up to {cut}: {head}");
        }
        assert!(!shown(path, text).contains("hunt"), "{path}");
    }
}

/// Somebody can write a file so that it takes long to read. None may keep the engine busy.
#[test]
fn a_file_that_repeats_itself_is_read_in_a_moment() {
    let long_key = "a".repeat(120_000);
    let numbers = "1,".repeat(60_000);
    let list = format!("{{\"{long_key}\": [{numbers}1]}}");
    let brackets = format!("{{\"{long_key}\": {}", "[".repeat(100_000));
    let repeated = |unit: &str| unit.repeat(256 * 1024 / unit.len());
    let mut files = vec![("a.json", list), ("a.json", brackets)];
    for (path, unit) in [
        ("pom.xml", "password="),
        ("pom.xml", "password:"),
        ("pom.xml", "<password>"),
        ("pom.xml", "password=xxxx="),
        ("pom.xml", "://a:b@"),
        ("pom.xml", "password='"),
        ("a.ts", "eyJ."),
        ("a.ts", "sk-A1b2-"),
        ("a.ts", "-----BEGIN A KEY-----"),
        ("a.sh", "mysql -pa "),
        ("a.sh", "curl -u a:b "),
        ("a.sh", "TOKEN=a "),
        ("a.toml", "a=1,"),
        ("a.toml", "password=a."),
        ("values.yaml", "key:\n  - "),
        ("values.yaml", "...\n"),
        ("values.yaml", "---\n"),
        ("values.yaml", "- "),
        ("a.yaml", "a: |\n\n\n"),
        (".env", "password="),
        (".env", "${A:-"),
        (".env", "A=\"\n"),
    ] {
        files.push((path, repeated(unit)));
    }
    for (path, text) in files {
        let start = std::time::Instant::now();
        let _ = withhold(path, &text);
        let took = start.elapsed();
        assert!(took.as_secs() < 20, "{path} {:?}: {took:?}", &text[..40]);
    }
}

#[test]
fn a_value_in_a_value_is_left_out_to_its_own_end() {
    for (text, secret) in [
        ("password=abc:token=\"x1y2 z3\"", "z3"),
        ("password=\"a token='b1c2\" d3e4'", "d3e4"),
        ("<add key=\"password\" token=a1b2>c3d4 e5f6</add>", "e5f6"),
        ("password=password=password=hunter2", "hunter2"),
    ] {
        let out = shown("web.config", text);
        assert!(!out.contains(secret), "{text}: {out}");
    }
}
