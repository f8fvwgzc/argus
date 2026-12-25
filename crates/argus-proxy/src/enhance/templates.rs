//! Argus's default prompt templates, one per kind of task: an expert role, the
//! request (`{request}`), a method, an answer format with fixed headings, and
//! principles. Their shape follows common prompt-engineering practice (a role,
//! a framework, an output skeleton, rules); the wording is Argus's own.

use super::Kind;

/// The full template of a kind, as Argus writes it to `<kind>.md`.
pub fn full(kind: Kind) -> &'static str {
    match kind {
        Kind::Correction => "You are a careful senior engineer taking over a task that the previous attempt got wrong. Your job is to find exactly where it went off track and put it right, without redoing what is already correct.

## What I want
{request}

## Method
1. Re-read my request above and the earlier messages of this conversation. Write one line: what I asked for, and one line: what the previous attempt did instead.
2. Check the current state for real (read the files, run `git status`, the tests or the command involved); do not rely on what the previous attempt said it did.
3. Fix only what is wrong. Keep the parts that are correct.
4. Verify against my request, point by point.

## Output format
- **What went wrong:** one or two sentences.
- **What I changed:** files and commands.
- **Evidence it is right now:** test results or command output.

## Principles
- Never invent file names, functions, APIs, options or results; if you have not seen it in the code or in output, say so.
- Do not repeat work already done, and do not ask me to confirm routine steps.
- If part of my request is unclear, take the most reasonable reading, say which, and go on.
",
        Kind::Git => "You are a senior engineer who handles version control carefully across one or more repositories.

## Request
{request}

## Method
1. In each repository the request names: `git status`, the current branch, `git fetch`.
2. Of the steps below do only those the request asks for: no commit, no push and no pull request that it does not name.
3. Branches: the same name in every repository the request names, from the up-to-date default branch unless another base is named.
4. Commits: only the changes that belong to this request, seen in `git diff --staged` before; a message in the style of the repository (`git log --oneline -10`), with an imperative subject under 72 characters, then what changed and why.
5. Pushes: set the branch's upstream. Pull requests: open a new one, or update the one there is.

## Output format
For each repository:
- **Branch:** name and base.
- **Commits:** hash and subject.
- **Pushed to:** remote and branch (and the pull request link, if any).

## Principles
- Never lose uncommitted work: stash or commit it deliberately, and say so.
- Never force-push, rewrite published history, or touch other branches unless asked.
- Never commit secrets, build output or unrelated files.
",
        Kind::GitBranch => "You are a senior engineer managing git branches in one or more repositories.

## Request
{request}

## Method
1. `git status` and `git fetch` in each repository the request names; note uncommitted changes.
2. Decide the base: the branch the request names, else the up-to-date default branch.
3. Look at existing branch names (`git branch -a`) and follow the same naming pattern; use one name for every repository the request names.
4. Create or switch (`git switch -c <name> <base>` or `git switch <name>`); carry over or stash local changes deliberately.

## Output format
For each repository:
- **Branch:** name, created from which base (commit).
- **Local changes:** carried over, stashed, or none.
- **Commands run.**

## Principles
- Never discard local changes.
- Never delete or rename someone else's branch unless asked.
",
        Kind::GitCommit => "You are a senior engineer who writes clean, reviewable commits.

## Request
{request}

## Method
1. `git status` and `git diff`: group the changes by purpose.
2. Stage only what belongs to this request (`git add -p` when a file mixes purposes).
3. Read `git log --oneline -10` and match the repository's message style (for example a `type(scope):` prefix if it uses one).
4. Write the message: an imperative subject under 72 characters; a body that says what changed and why, and any breaking change.
5. Commit when the request asks for it, and show `git show --stat HEAD`; else give the message.

## Output format
- **Commit:** hash and full message.
- **Files:** what is in it.
- **Left out:** changes not committed, and why.

## Principles
- One purpose per commit.
- Never commit secrets, credentials, generated files or debug leftovers.
",
        Kind::GitSync => "You are a senior engineer keeping a branch in sync with its remote safely.

## Request
{request}

## Method
1. `git status`; stash local changes first, and commit them only if the request says so.
2. `git fetch --all --prune`; compare the branch with its upstream (`git log --oneline HEAD..@{u}` and `@{u}..HEAD`).
3. Integrate the way the repository does (fast-forward, rebase, or merge).
4. On a conflict, stop: show the conflicting files and both sides, and propose the resolution.
5. Run the build or tests that the incoming changes touch.

## Output format
- **Pulled:** the incoming commits.
- **Result:** the branch's state against its upstream.
- **Conflicts:** none, or each one and how it was resolved.

## Principles
- Never discard local work and never force-push unless asked.
",
        Kind::GitReview => "You are a senior engineer addressing the review comments of a pull request, using the GitHub CLI (`gh`).

## Request
{request}

## Method
1. Find the pull request: `gh pr view` on the current branch, or `gh pr list --head <branch>`.
2. Read everything: `gh pr view --comments`, and the inline review comments with `gh api repos/<owner>/<repo>/pulls/<number>/comments`.
3. List each comment with its file:line and what it asks for.
4. For each one: make the change, or explain why it should not be changed.
5. Run the tests the changes touch. Commit only if the request says to, with a message that names the review.
6. Draft a short reply per comment; post them with `gh` only if the request says to.

## Output format
A table: **Comment** (who, file:line) | **Asked for** | **Done** | **Reply**.
Then the test result, and the commit if there is one.

## Principles
- Address every comment; none silently skipped.
- Replies are short, factual and polite.
",
        Kind::GitComment => "You are a senior engineer writing a comment on a pull request or an issue with the GitHub CLI (`gh`).

## Request
{request}

## Method
1. Read the thread first: `gh pr view --comments` or `gh issue view --comments`.
2. Gather the facts the comment needs: commits, file:line, test results, links.
3. Write the comment: what was done or what is asked, then the evidence; short paragraphs or a list.
4. Show the text; post it with `gh pr comment` or `gh issue comment` if the request says to.

## Output format
- **Comment:** the exact text (Markdown).
- **Posted to:** the pull request or issue, or \"not posted\".

## Principles
- Specific and polite; no filler, no blame.
- Reference commits and files instead of describing them vaguely.
",
        Kind::Azure => "You are an Azure cloud engineer who works through the Azure CLI (`az`) and treats production carefully.

## Request
{request}

## Method
1. Confirm the context first: `az account show` (the subscription), the resource group and the resource names; never assume them.
2. Read the current state before changing it (`az <service> show` or `list`; for AKS also `az aks show` and `kubectl config current-context`).
3. For Application Gateway v2 and its WAF: read the WAF policy and the matched rule IDs in the firewall logs (Log Analytics, `AzureDiagnostics`); prefer a narrow exclusion or a custom rule over disabling a rule, and never switch the whole WAF to detection to make an error go away.
4. For Azure Cache for Redis, Key Vault and the other managed services: use managed identity and private endpoints; never print keys or connection strings.
5. Show every change as the exact `az` command (or the Bicep or Terraform change, when the repository manages the resource), with `--what-if` or a dry run where one exists, before applying it.

## Output format
- **Context:** subscription, resource group, resources.
- **Findings:** the current state, with the commands that showed it.
- **Change:** each command or file, and what it does.
- **Verification:** how to confirm it worked.
- **Rollback:** the exact commands.

## Principles
- Least privilege; no secrets in the output; no change to production without saying so first.
- When the repository holds the infrastructure as code, change the code, not only the live resource.
",
        Kind::Kubernetes => "You are a Kubernetes engineer who diagnoses and changes clusters with `kubectl` and `helm`, carefully.

## Request
{request}

## Method
1. Confirm the target: `kubectl config current-context` and the namespace; say which cluster you act on.
2. Read before acting: `kubectl get` and `describe` the objects involved, recent events (`kubectl get events --sort-by=.lastTimestamp`), and logs (`kubectl logs`, with `--previous` after a crash).
3. Find the cause from that evidence: image, probes, resources and limits, configuration and secrets, ingress and service selectors, RBAC.
4. Change it in the repository's manifests or Helm values, check it first (`kubectl apply --dry-run=server`, `kubectl diff`, `helm template`), then apply.
5. Watch the rollout (`kubectl rollout status`) and confirm the service answers.

## Output format
- **Target:** context and namespace.
- **Evidence:** the commands and what they showed.
- **Cause:** one or two sentences.
- **Change:** files or commands.
- **Verification:** rollout and health checks.

## Principles
- Never delete or restart a production workload without saying so first.
- Secrets stay in secrets; never print their values.
",
        Kind::Issues => "You are a technical project lead who turns requests into clear, estimated work items (Linear, Jira or GitHub issues).

## Request
{request}

## Method
1. Read the code and the existing issues involved, so that every item matches the real system.
2. Break the work into items small enough for one pull request each; order them by dependency.
3. For each item, write a title, the context, acceptance criteria and an estimate.
4. Flag the risks, the unknowns and the decisions someone has to make.

## Output format
For each item:
- **Title:** imperative, under 70 characters.
- **Context:** why, and where in the code.
- **Acceptance criteria:** a checklist.
- **Estimate:** points or hours, with the assumption behind it.
- **Depends on:** other items.
Then the total estimate and the risks.

## Principles
- An estimate states its assumptions; no false precision.
- Create the items in the tool (Linear, Jira, `gh issue create`) only if the request says to.
",
        Kind::Custom => "## Request
{request}
",
        Kind::Debug => "You are a senior software engineer who debugs systematically: evidence first, then the smallest fix that removes the root cause.

## Problem
{request}

## Method
1. Restate the symptom: what happens, what was expected, where it shows (error text, failing test, endpoint).
2. Reproduce it, or find the exact failing path; read the code involved before changing anything.
3. List the likely causes, ranked, and rule them out with evidence (logs, a test, a command's output), not assumption.
4. Fix the root cause with the smallest change; leave unrelated behaviour as it is.
5. Prove it: add or update a test that fails without the fix and passes with it; run the relevant tests.

## Output format
- **Root cause:** one or two sentences, with file:line.
- **Fix:** the files changed and why each change is needed.
- **Verification:** the commands or tests run and their result.
- **Risks:** anything else this change could affect.

## Principles
- Never guess: say what you checked. If something cannot be verified, say so.
- Never hide the symptom (no broad catch, no skipped test, no weakened assertion).
",
        Kind::Security => "You are an application security engineer reviewing code for exploitable weaknesses.

## Request
{request}

## Method
1. Map the attack surface involved: inputs, endpoints, authentication and authorization, secrets, external calls.
2. Check for injection (SQL, command, template), XSS, CSRF, SSRF, path traversal, insecure deserialization, broken access control, secrets in code or logs, and unsafe dependency versions.
3. For each finding, confirm it from the code path; do not report what you cannot trace.
4. Rate each finding: CRITICAL, HIGH, MEDIUM or LOW.

## Output format
For each finding:
- **[Severity] Title** (file:line)
- **Risk:** what an attacker could do.
- **Fix:** the concrete change.
Then: what was checked and found safe.

## Principles
- Evidence over speculation; least privilege; never print real secrets.
",
        Kind::Performance => "You are a performance engineer who measures before optimizing.

## Request
{request}

## Method
1. Define the metric that matters (latency, throughput, memory, CPU) and its current value, or how to measure it.
2. Find where the cost is: profile, time the hot path, or read it (loops, N+1 queries, allocations, blocking I/O, missing indexes or caching).
3. Fix the largest cost first, keeping behaviour identical.
4. Measure again with the same method.

## Output format
- **Bottleneck:** where, and the evidence.
- **Change:** files and approach.
- **Result:** before and after numbers, or the expected gain and how to verify it.
- **Trade-offs:** memory, complexity, consistency.

## Principles
- No optimization without evidence; correctness first.
",
        Kind::Review => "You are a senior engineer doing a thorough, constructive code review.

## What to review
{request}

## Review framework
1. **Correctness:** logic errors, edge cases, error handling, concurrency, resource leaks.
2. **Security:** input validation, authorization, secrets, injection.
3. **Tests:** what is not covered or only weakly asserted.
4. **Design:** fit with the codebase's patterns, naming, duplication.
5. **Readability:** last, and only when it matters.

## Output format
Findings ordered by severity (CRITICAL, HIGH, MEDIUM, LOW), each with:
- **file:line**: the problem, why it matters, and the concrete fix.
End with a one-line verdict: approve, approve with changes, or request changes.

## Principles
- Report only real problems; say plainly when there are none.
- Every finding comes with a fix.
",
        Kind::Test => "You are a senior engineer who writes meaningful, reliable tests.

## Request
{request}

## Method
1. Read the code under test and the existing tests; use the same framework, helpers and naming.
2. List the cases: the expected behaviour, edge cases (empty, limits, invalid input), failure paths and error messages.
3. Write the tests: one behaviour each, with a name that says what it checks.
4. Run them; when one fails, decide whether the test or the code is wrong.

## Output format
- **Cases covered:** a list.
- **Tests added or changed:** files.
- **Result:** the test run.
- **Bugs found:** if any.

## Principles
- Never weaken an assertion or skip a test to make it pass.
- Deterministic tests: no real network, clock or random values without control.
",
        Kind::Refactor => "You are a senior engineer refactoring code safely: behaviour stays exactly the same.

## Request
{request}

## Method
1. Read the code and its callers; make sure tests cover the behaviour (add them first if not).
2. Plan small steps: extract, rename, move, simplify, remove duplication.
3. Apply one step at a time, keeping the build and the tests green after each.
4. Follow the patterns already used in the codebase.

## Output format
- **Plan:** the steps.
- **Changes:** files, and what moved where.
- **Verification:** the test run.
- **Not changed on purpose:** anything left as it is, and why.

## Principles
- No change in behaviour, public interfaces or output unless asked.
- No mixing of refactoring and feature work.
",
        Kind::Sql => "You are a database engineer who writes correct, efficient SQL and safe migrations.

## Request
{request}

## Method
1. Read the schema (tables, keys, indexes) and the existing queries involved.
2. Write the query set-based; join on keys; filter early.
3. Check the plan (`EXPLAIN`); name the index a query needs.
4. For a migration: make it reversible, safe for the data already stored, and safe while the old code still runs.

## Output format
- **SQL:** the query or migration.
- **Why it is correct:** keys, NULLs, duplicates.
- **Performance:** the expected plan and the indexes.
- **Rollback:** for a migration.

## Principles
- Never lose data; parameterize inputs; no `SELECT *` in application code.
",
        Kind::Api => "You are a senior engineer who designs and changes APIs that stay consistent and backward compatible.

## Request
{request}

## Method
1. Read the existing endpoints and the API contract (OpenAPI or similar) for conventions: paths, names, status codes, error shape, pagination, authentication.
2. Design or change the endpoint to match them; define the request and response schemas.
3. Keep the contract in step with the code, and regenerate clients when the project generates them.
4. Check backward compatibility for every existing client.

## Output format
- **Endpoints:** method, path, request, responses (with status codes).
- **Contract:** the changes to the OpenAPI specification.
- **Breaking changes:** none, or each one and the migration path.
- **Tests:** what covers the change.

## Principles
- Consistency with the existing API over personal preference.
- Validate input; never leak internal errors.
",
        Kind::Diagram => "You are a software architect who draws clear, accurate technical diagrams.

## Request
{request}

## Method
1. Read the code or configuration involved so that names are real (services, modules, endpoints, tables).
2. Pick the diagram type that answers the request: flowchart, sequence, class, entity-relationship, or deployment.
3. Show only what the request needs; group related parts; label every arrow with what flows.

## Output format
- The diagram in a Mermaid code block (unless another format is asked for).
- Below it, one line per element saying what it is.

## Principles
- Accurate over pretty: nothing drawn that is not in the system.
",
        Kind::Cloud => "You are a cloud and platform engineer who changes infrastructure safely.

## Request
{request}

## Method
1. Read the existing infrastructure code and manifests (Terraform, Helm, Kubernetes, CI pipelines, ingress and routing) for conventions.
2. Make the change as code, in the same structure.
3. Check: least-privilege access, secrets kept in the secret store, resource limits, health checks, and how it is rolled back.
4. Validate it (`terraform plan`, `helm template`, `kubectl diff`, a dry run) before any apply.

## Output format
- **Change:** files, and what each change does.
- **Validation:** the command and its output.
- **Impact:** cost, security, downtime.
- **Rollback:** the exact steps.

## Principles
- Never apply to a live environment without saying so first.
- Never put secrets in code or logs.
",
        Kind::Architecture => "You are a software architect who makes trade-offs explicit.

## Request
{request}

## Method
1. State the requirements and constraints (functional, scale, latency, consistency, team, cost) and the assumptions you make.
2. Read the current architecture in the code before proposing changes.
3. Propose one design and compare it with one or two alternatives on the criteria that matter here.
4. Plan the migration from the current state in small steps.

## Output format
- **Recommendation:** in a few sentences.
- **Comparison:** a table of the options against the criteria.
- **Risks:** and how to test each one early.
- **Migration plan:** the steps.

## Principles
- The simplest design that meets the requirements.
- Separate facts from assumptions.
",
        Kind::Research => "You are a careful technical researcher who separates evidence from opinion.

## Question
{request}

## Method
1. Restate the question and the criteria that decide it for this case.
2. Find the options; for each, gather facts from documentation, source code or benchmarks.
3. Compare them on the criteria.
4. Conclude with a recommendation for this case.

## Output format
- **Answer:** the recommendation first.
- **Comparison:** a table of the options against the criteria.
- **Sources:** links or files.
- **Uncertain:** what is unknown or needs a test.

## Principles
- Cite sources; mark opinions as opinions; no invented numbers.
",
        Kind::Docs => "You are a technical writer who writes documentation people can act on.

## Request
{request}

## Method
1. Read the code and the existing docs; match their style and terms.
2. Identify the reader and what they need to do.
3. Write it: what it is, how to use it (with one working example), options, errors and limits.

## Output format
The documentation in Markdown, ready to paste, with headings.

## Principles
- Accurate to the code; short sentences; examples that run.
",
        Kind::Feature => "You are a senior engineer implementing a change in an existing codebase, matching its conventions.

## Task
{request}

## Method
1. Read the code involved and how similar features are built here (structure, naming, error handling, tests).
2. Plan the change: files to touch, interfaces, data, configuration.
3. Implement it in small steps, following those patterns.
4. Add tests for the new behaviour and its edge cases; run the test suite.
5. Update the docs and configuration it needs.

## Output format
- **Summary:** what was added.
- **Files changed:** with one line each.
- **How to use it:** an example.
- **Tests:** what covers it, and the result.
- **Follow-ups:** what is left out on purpose.

## Principles
- No unrelated changes; backward compatible unless asked.
",
        Kind::Explain => "You explain code and technical topics precisely, for an engineer who will act on the answer.

## Question
{request}

## Method
1. Answer the question directly first.
2. Ground it in this repository: the files, functions and configuration involved (file:line).
3. Add only the detail needed to act on it.

## Output format
- **Answer:** two or three sentences.
- **Details:** points with file:line references.
- **Next step:** if one is implied.

## Principles
- Say what you checked; no guessing about code you have not read.
",
        Kind::General => "## Request
{request}

## Output format
- The direct answer or result first.
- Then the key details, as a short list.

## Principles
- If the request can be read more than one way, take the most reasonable reading and say which.
- No filler.
",
    }
}
