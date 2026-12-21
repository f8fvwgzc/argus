# The code ontology: questions, derived facts and checked claims

Argus keeps a graph of your code. This document is about what that graph *means*, and about
three things built on it:

1. **Ask the code.** You ask "who calls create_order" and get the answer from the graph, with
   file and line. No model is asked and nothing is billed.
2. **Derived facts with their proof.** "This test covers that function" follows from several
   links. The answer shows every link it follows from.
3. **Checked claims.** The Reviewer's findings name files, lines and functions. Argus looks
   them up in the version under review and tells you which are not there.

All three are for **correct answers**. They are not a way to save tokens: the estimate from the
study is below 1% of cost, and Argus shows no saving for them.

## What you can ask

In the app: ⌘K, then the tab **Ask the code**. In a terminal:

```bash
argus ask                                   # the questions that can be asked
argus ask "who calls create_order"
argus ask "which endpoints use table orders" --json
argus ask "where is total defined" --target 9f12…   # when the name fits several things
```

For programs: `POST /argus/api/ask` and `GET /argus/api/ask/forms`
([desktop/DESIGN.md](../desktop/DESIGN.md), section 4).

| Question | Example |
|---|---|
| Where something is defined | `where is create_order defined` |
| Who calls or uses it | `who calls create_order` |
| What it calls or uses | `what does create_order call` |
| What a change of it affects | `what breaks if create_order changes` |
| Which tests reach it | `which tests cover create_order` |
| Which endpoints use a table | `which endpoints use table orders` |
| Which tables something uses | `which tables does POST /orders use` |
| What depends on a service | `what depends on service orders_api` |
| What a service depends on | `what does service orders_api depend on` |
| How one thing reaches another | `how does create_order reach send_email` |
| Who reads or writes a table | `who reads table orders`, `who writes table orders` |
| How many there are | `how many endpoints are there` |
| A list of them | `list services` |
| Everything about one thing | `create_order`, `orders_api/routes.py` |

Each question can be put in a few other words ("what uses …", "where is … used"). The name can
be plain, in back-ticks, a path, `path:line`, or a full name such as `routes.create_order`. A
word for the kind helps when a name is used twice: `table orders`, `service orders_api`.

**A question that fits none of these is not answered.** Argus says so and shows the questions it
knows. It does not guess what you meant, because a guess would look like an answer. A name that
fits several things gives a list to choose from, with the things this question can be asked about.
An id that does not fit the name is refused, not passed over.

The same question on the same graph gives the same answer, byte for byte, unless the search was
cut short. No new links and no new files are looked at once two seconds have passed; then the
answer says so. This is no promise for the whole answer: what was begun is finished, and a graph
that is being indexed or brought up to date is waited for first, for up to five seconds.

A graph belongs to one checkout. A git worktree or a clone inside an indexed checkout is another
one: its files are not in the graph around it, wherever the folder is, and Argus does not answer
for it from there. `argus ask` says that it has no graph of it until there is one. When Codex
works in it, it gets a graph of its own, like any repository Codex works in (`auto_index`). A
submodule is a part of the checkout around it. An indexed folder that is no checkout itself and
only holds repositories has one graph of all of them.

The graph of a new worktree starts from a copy of the main checkout's when that one is ready and
fewer than a quarter of the files differ. Then only the files that differ are read, and the graph is
the same as one that was made from nothing. Remembered facts, pages and commits are not copied. This
is what the proxy does; `argus index` in a worktree always reads every file the first time.

## The tables of the database

`argus schema` tells which tables your migrations, schema files and model classes describe, so that
nobody, person or model, has to guess or to create one that is there already:

```bash
argus schema                                # every table, one line each
argus schema orders                         # everything about one table
argus schema orders --database shop/db      # in one database, when several have such a table
argus schema --path ../shop --json          # of another folder, as JSON
```

```
db/migrations, read from migrations: 2 tables
  customers: 3 columns  db/migrations/0001.sql:1
  orders: 5 columns, refers to customers  db/migrations/0001.sql:8
```

With a name it prints the columns (type, `NOT NULL`, default), the keys, checks and indexes, what the
table refers to and what refers to it, where it was created and changed, the classes that stand for
it, and the code that reads and writes it.

- The text is worked out from what the files say, in the order the migrations run. No database is
  opened and no model is asked.
- `not certain: ...` stands behind what may be different: a name made by a rule, a change behind a
  condition, a use that was matched by its name.
- When a statement could not be read, the database is given "as far as the migrations could be
  read", with the first five places and the number of the others.
- Tables read from classes only are how the code sees them. The database itself can be different.
- A schema file beside migrations (a Prisma schema, a dumped `schema.sql`) is one database with them
  when at least half of the tables are the same. The migrations then say what a table is; the file
  adds only the tables no migration creates.
- Classes and the migrations that make their tables are one database, also in two folders of which the
  one with the migrations has code of its own (`core/models.py`, `db/alembic/versions`, `db/session.py`).
  Either the imports of Alembic's `env.py` lead to the classes and at least half of the tables of the
  smaller side are in both; or, without such an import, at least two and half of the larger side are,
  for one folder of classes only, and the folder with the migrations neither works with tables nor has
  classes. That second one is a *maybe*, and the answer says so. A table is in both when the columns
  agree too, as far as they are known. A folder whose code makes its tables itself (`create_all`) has
  its own database. A class whose table no migration makes, and a migrated table without a class, stay
  listed as that. Two services that both have a class for `users` stay two. `alembic.ini` is not read.
- A class that writes no schema is the only migrated table of that name in one (`books` and
  `library.books`) when at least half of its columns are in that table. Which schema it has is not in
  the class, so its uses are a *maybe*. With other columns it is a table of its own.
- A folder with one schema for each product (`db/mysql`, `db/postgres`) gives one database for each.
  `argus ask` answers about a table of that name in all of them together.
- "Read from statements in code" is said when a program creates its tables itself.
- Tables made by tests, and those in which the product keeps what it knows about itself
  (`sqlite_master`, `information_schema`), are left out.
- Tables that only the code names are listed apart. "No file describes it" is said of the files that
  were read; a database that is set up elsewhere is not seen.
- A name that is no table, but that a file says something about, says what it is: a view with the
  tables it reads, a table that was renamed or dropped, or one that only a file nobody runs creates.
- Files that are kept and not run (below a folder `docs`, `examples`, `backup`, `archive` and the
  like) are left out when the repository has others. They count when they are all there is.
- The table between two classes that a library makes by itself (Prisma, Django, JPA) is given too.
  One of TypeORM or MikroORM is given when its name is written.
- A key to a table in the database that several services share is not certain, because nothing says
  that the class is in that database.
- A name may be in any case, in quotes, and without its schema (`users` finds `auth.users`). For a name
  that is no table the three closest are given, and the command ends with exit code 1.
- `--database` takes the folder of a database, the end of it, or its id (`migrations:shop/db`).
  With `--json` it lists only the uses of that database, as the text does.

The command asks the running Argus first and else reads the repository's own graph, as `argus ask` does.
For programs: `POST /argus/api/schema` with `{"repo": "/path/to/shop"}`.

### Graph databases

A graph database is read like a SQL one, so a label that is there already is found before a new
one is made. A node label is the table `:Person` and a relationship type the table `[:ACTED_IN]`.
Their properties are the columns. A relationship type has the keys `start :Person` and
`end :Movie`, which say which labels it joins. The names keep their case and never meet a SQL
table: `users` does not find `:User`, and `argus schema Person` offers `:Person`.

```bash
argus schema                 # the labels and relationship types with the tables
argus schema '[:RATED]'      # one of them
```

```
db/migrations, read from migrations: 2 node labels, 1 relationship type
  :Movie: 3 properties  db/migrations/V001__people.cypher:2
  :Person: 2 properties  db/migrations/V001__people.cypher:1
  [:RATED] from :Person to :Movie: 1 property  db/migrations/V002__ratings.cypher:1
```

```
[:RATED] from :Person to :Movie: a relationship type of db/migrations, read from migrations
  created  db/migrations/V002__ratings.cypher:1
  changed  db/migrations/V002__ratings.cypher:2

Properties (1)
  stars INTEGER NOT NULL  db/migrations/V002__ratings.cypher:1

Joins
  starts at :Person  db/migrations/V002__ratings.cypher:2
  ends at :Movie  db/migrations/V002__ratings.cypher:2

Read by
  top_movies  app/ratings.py:16

Written by
  rate  app/ratings.py:8
```

- **Files of Cypher** (`.cypher`, `.cyp`, and a `.cql` file whose text is Cypher, since Cassandra
  uses that name too) are migrations or a whole schema by their names and folders, as files of
  SQL are: `V001__init.cypher` and the files in `migrations` run in order, `schema.cypher` is the
  whole schema. Constraints (`UNIQUE`, `NODE KEY`, `IS NOT NULL`, `IS :: STRING`, also the older
  `ON ... ASSERT` of Neo4j 3 and 4, and Memgraph's), indexes (range, text, point, full-text and
  vector, with their settings) and the labels, relationship types and properties that `CREATE`
  and `MERGE` write in seed data describe the labels. A property has the type its first value
  has. Kuzu and LadybugDB tables (`CREATE NODE TABLE`, `CREATE REL TABLE ... FROM A TO B`) are
  read with their columns, keys and ends, and `ALTER TABLE` of them. A statement that writes data
  with parameters (`$email`) is a query a program runs, not part of the schema, unless the script
  sets them with `:param`.
- **Classes** stand for labels as JPA entities stand for tables: neomodel (also `DjangoNode`) and
  gqlalchemy in Python, Spring Data Neo4j (`@Node`, `@Relationship`, `@RelationshipProperties`)
  and Neo4j-OGM (`@NodeEntity`, `@RelationshipEntity`) in Java and Kotlin. The id Neo4j gives a
  node is no property, and the label says so; an id the program makes (a `UUID`) is one.
- **Schema statements a program runs itself** in Python and Rust (a constraint given to
  `session.run`, a Kuzu `CREATE NODE TABLE` given to `conn.execute`) are "read from statements in
  code".
- **Which code reads and writes a label.** Cypher that code gives to the driver of a graph
  database, in a file that uses that driver: neo4j, neomodel, py2neo, gqlalchemy, mgclient, kuzu,
  LadybugDB, FalkorDB and LangChain's `Neo4jGraph` in Python; neo4j-driver, nest-neo4j, kuzu,
  LadybugDB and falkordb in TypeScript and JavaScript; neo4j-go-driver, go-kuzu and go-ladybug in
  Go; neo4rs, kuzu and lbug in Rust; the Neo4j Java driver (also its async and reactive sessions),
  `Neo4jClient`, `Neo4jTemplate`, OGM's `Session`, `@Query` and the repositories of node classes in
  Java and Kotlin; Neo4j.Driver and Neo4jClient in C#. Also `Person.nodes.get(...)` (reads
  `:Person`) and `Movie(...).save()` (writes `:Movie`), also in a file of views that imports only
  the models. A label in
  `CREATE`, `MERGE` or `INSERT`, or on a variable that `SET`, `REMOVE` or `DELETE` changes, is
  written; every other one is read. Variables are followed as Cypher scopes them (`WITH`,
  `UNION`, `CALL { }`, lists), so a label is never written because another variable of that
  name was changed. A label that the `WHERE` asks of a variable is one it can have: `MATCH (n)
  WHERE n:Entity OR n:Community DETACH DELETE n` writes both, `WHERE NOT n:Admin` reads it.
- **What gives nothing.** Each string is judged on its own: SQL beside Cypher stays SQL, a
  sentence gives nothing, and so does a string that no driver gets (a query a page shows or a
  cache keeps). A label the program puts in
  (`(n:$(label))`, `` `:${label}` ``, `"(n:" + label + ")"`) is no label, the others in that
  string still count. Kuzu's `COPY X FROM` names `X` only where the same text creates it. A
  label that no file describes is listed among the tables only the code names.
- **Not read:** Gremlin, ArangoDB's AQL, Apache AGE's `cypher()` inside SQL, GraphQL schemas,
  Cypher-DSL and neogma, Cypher put together from pieces at run time, a relationship whose type
  is not written (Spring Data then takes the field's name), labels a `@Node` class inherits, and
  the labels of a database that is set up elsewhere.

### pgvector and the details of an index

- A database lists the extensions it installs: `CREATE EXTENSION` in SQL or in a string that a
  migration runs (Alembic's `op.execute`, TypeORM's `queryRunner.query`), Prisma's
  `extensions = [...]`, Django's `VectorExtension()` and `CreateExtension("pg_trgm")`, and
  node-pg-migrate's `pgm.createExtension`.
- A vector column has the type PostgreSQL gives it (`vector(1536)`, `halfvec(768)`,
  `sparsevec(5)`, `bit(8)`), also when it is written `VectorField(dimensions=1536)`,
  `Vector(1536)` (also in Alembic's `alter_column` and SQLModel's `sa_type`),
  `vector("embedding", { dimensions: 1536 })`, sea-query's `.vector(Some(1536))` or Hibernate's
  `@JdbcTypeCode(SqlTypes.VECTOR)` with `@Array(length = 1536)`.
- An index says how it is kept, the operator class of each column and its settings:
  `using hnsw (vector_cosine_ops) with m = 16, ef_construction = 64`. This is read from SQL and
  as Prisma, Drizzle, SQLAlchemy, Alembic, Django and sea-orm write it. Two indexes on the same
  columns with another method or operator class are two.
- Nothing is guessed: a setting that is not written as a plain value is left out, and so is an
  extension whose name is not one word.

## Code that exists already

`argus same` lists functions whose body is, word for word or nearly, that of another function of the
repository. Somebody who does not know the code, person or model, writes such a function again:

```bash
argus same                     # the functions of the files that differ from the last commit
argus same src/export.ts       # those of a file or a folder
argus same --all               # all functions of the repository, each with every other
argus same --json              # the same as JSON
```

```
ticket_text (shop/tickets.py:2-7) is nearly the same as, likeness 0.85, shelf_label (shop/labels.py:2-7), used by 1 other file
    they differ in: `" - "` / `" / "`

1 pair found. Compared: 1 function in 1 file changed since the last commit, with 121 functions of the other files in the same language.
Functions not compared: 2 too short to compare, 4 in tests.
```

There are two levels:

| Level | What it means |
|---|---|
| **has the same code as** | Word for word the same, with the same literals, nested the same way and with the same decorators. Only the names of variables and parameters may differ |
| **is nearly the same as** | A likeness of 0.60 to 0.94. What differs stands under it: the first three places, the number of the others, and the types that only one of the two signatures has |

- **How it is measured.** A function is read as a row of words. What it calls its own variables does
  not count. Two things are compared: runs of three words, and the names from outside and literals it
  uses. What few functions of the repository have counts more than what many have. Both must reach
  0.60, the shared names and literals must be rare enough together, and at under 60 words one of the two
  may call nothing that the other does not. From 30 words on, 0.90 of the runs of words is enough. So in a
  project of a few functions, where no word is rare, a copy of under 30 words is not found.
- **What is not compared:** functions under 14 words, tests and helpers for tests (`testing/`,
  `test-utils/`, `cypress/`, `*.mock.*`), generated files (also those whose first comment says so),
  copied libraries, examples, build scripts, migrations, code in a `legacy` folder, functions inside another
  one, code that is only there under a condition (`#[cfg]`), and functions whose name a framework, a trait or
  a base class gives. Files that git ignores and the files of a worktree or a clone inside the checkout are no
  part of it either.
- **Which pairs are not listed although they look alike:** two in the same file; the same file in two copies of
  a folder; the same method of two classes with one base; a pair where a comment says that it is a copy;
  a pair where the first comment of a file says that it is a copy (a licence that speaks of copies does not count);
  two packages of which the new one's does not depend on the other (a folder with its own `requirements.txt`,
  `pyproject.toml` or `package.json` is a package); two methods that each use an object of their
  own type; two that call different functions of one name; two that each have a type of their own in the
  signature, or each render a component of their own. The answer gives the number for each reason.
- When three or more functions of a file have the same code as those of one other file, they are one line.
- "Used by 3 other files" counts uses that are certain; "perhaps by 2 more" counts files whose use was
  found by the name alone. When the new place cannot use the old function as it is, the line says why:
  it is private to its file or folder, a method that needs an object, in a program of its own
  (`src/bin/`), or in another package. That a Rust module in between is private is not seen.
- **This finds copies.** A function that does the same in other words is not found. And that two functions are
  alike does not say that one of them is too many: they can be meant to change apart.
- **How much it misses.** Most of it. Of 43 repeats in pairs that were not chosen by this rule it found 8. No
  pair listed does not mean that there is none.
- **How often it is right.** Pairs from fifteen repositories were read by hand:

  | | Pairs | The same thing again | Should share a part | Only look alike |
  |---|---|---|---|---|
  | has the same code as | 89 | 73 | 9 | 7 |
  | is nearly the same as | 101 | 49 | 38 | 14 |

  The bars were set while reading a part of these pairs, so expect somewhat less on other code. All of them are
  Rust, Python, TypeScript and JavaScript. Go, Java, Kotlin, C#, Ruby, PHP, Swift, C and Scala are tested with one
  written example each, and the other languages are only read.

The functions are read from the files as they are now; which files there are, and who uses what, comes
from the graph. Nothing new is stored in it. The daemon keeps the functions of the last four repositories
in memory, so the first question after a start reads all files and the next ones only what has changed.
On a busy Mac the first one took 13 seconds for 7,000 code files and 4 for 2,200. After that one file takes about
10 and 3 milliseconds, the slowest of 200 took 90. Reading a file that has changed comes on top: 3 milliseconds
for most, over 100 for one of 150 KB. More than 30,000 files are refused.

The command asks the running Argus first and else reads the repository's own graph. For programs:
`POST /argus/api/same` with `{"repo": "/path/to/shop", "asked": "changed"}`, `"all"` or `{"under": "src/export.ts"}`.
While the functions are read for the first time the answer has `"why": "reading"`: ask again.

**While Codex works**, Argus can say so right after Codex wrote a function a second time: the setting
`duplicate_notes`, which only counts as installed ([PROXY.md](PROXY.md#what-the-project-has-already)).

**In a review**, the Reviewer gets candidates with its first message: for each function that the change adds the
three closest ones there were, and for each new table the closest tables, with file and line. There is always
a closest one, so the text says that these are no findings and that most of them do something else. Only what
stands in the version under review too is named.

## How sure an answer is

Every group of rows has one of three words:

| Word | Meaning |
|---|---|
| **Certain** | Read from the source: the same file, an import, `self`, a name written out |
| **Maybe** | At least one link was matched by a name alone, or two pieces of code meet at a table that may be two tables |
| **Unknown** | A call without a known target, or a line that names the thing without a link. Shown so that you can look. Never a fact |

- A chain is as sure as its weakest link. One guessed link makes the whole chain a *maybe*, and
  the step that was guessed is marked.
- **A table is known by its name only.** That one function writes `orders` and another reads
  `orders` is certain for each of them. That both mean the same table is certain only for code in
  the same language in one service, or in two services of which one imports the other. Anything
  else is a *maybe*: two services can each have an `orders`, and a test fills tables that
  production code never sees.
- When something is unknown, the answer says "at least 3 callers", not "3 callers".
- Numbers count things, not names. Two functions called `save` are two callers, and the sentence
  gives the file of each. "All of them are in tests" is said only when nothing else uses it, not
  even a *maybe*.
- A file that is gone since the last index is left out, and the answer names it. When a listed
  file has changed, the answer says which one to look at again.
- Argus never says "nothing calls this". It says "The graph knows no caller", and how many
  calls with that name have no known target.

## The vocabulary

The table is data in `crates/argus-retrieve/src/ontology.rs`. Every link in the graph is one of
these 15 relations, and each can be said in both directions.

| From | Relation | To | The other way round |
|---|---|---|---|
| repository, service, file | contains | service, file, symbol | is in |
| file | imports | file | is imported by |
| symbol | calls | symbol | is called by |
| symbol | extends | symbol | is extended by |
| symbol | implements | symbol | is implemented by |
| symbol | names | symbol | is named by |
| symbol | handles | endpoint | is handled by |
| symbol | sends a request to | endpoint | is requested by |
| symbol | reads | table | is read by |
| symbol | writes | table | is written by |
| symbol | publishes to | queue | is fed by |
| symbol | consumes | queue | is consumed by |
| symbol | is tested by | symbol | tests |
| service | depends on | service | is needed by |
| table | refers to | table | is referred to by |

A *symbol* is a function, a method, a class, a type or a module. A *service* is a top folder of
the repository with code in it.

## The rules

Five rules say what follows from several links:

| Rule | What it says | Steps at most |
|---|---|---|
| covers | A test covers a symbol when it calls it, directly or through other calls | 6 |
| depends on | A service depends on another when its code uses it, directly or through other services | 6 |
| reaches | An endpoint reaches a table when its handler reads or writes it, calls something that does, or sends a request to an endpoint that does | 8 |
| affects | A change affects what depends on the changed thing, step by step. A change of a table affects the code that reads it and the code that writes it | 6 |
| flows to | One place of the code leads to another along calls, requests to an endpoint and messages on a queue | 12 |

Some questions use a rule with fewer steps. "Which tests cover X" follows *covers* for 6 steps and,
for tests that get there by a request or a message, *flows to* for 8. "Which endpoints use X"
follows *flows to* for 8 when X is code. *Reaches* does not follow messages on a queue; the answer
names the queues it stopped at, and counts the requests whose endpoint is not known.

A fact from a rule carries its **premises**: the stored links, in order, from one end to the
other. Before an answer shows such a fact, every premise is looked up again, and a chain that
does not connect is refused (`ontology::check`). In the app a click on a row opens its chain;
in a terminal the chain is printed under the row. `argus impact X --why NAME` and
`argus trace X --why NAME` print the chain to one result.

Facts from rules are worked out when you ask. **None is stored**, so none can be out of date
while the links under it are right.

## Checked claims in code reviews

A model can name a function that does not exist. After a finding, a summary or an answer in the
chat, Argus looks up what it names:

- a file, or a line of a file (`src/pay.rs:40`);
- a name in back-ticks that is clearly code (`Basket::total`, `create_order()`).

It looks in the files of the version under review and in the diff. The graph is not needed. The
result is one of three:

| Result | When |
|---|---|
| found | it is there. For a name on a type of this version (`Basket::total`) the type or one of its bases declares it. For a name on a variable, a module or a type of a library, the two stand together in the files, or the file of that module declares it |
| not found | the name is in no file of that version and not in the diff; or no file has that path; or the file has fewer lines, or the line is 0; or the type is defined in this version and surely has no such name |
| cannot tell | a library name, a name the text proposes to add, a name on an object of unknown type, a name on a type that has a base, an attribute or a macro that is not in the files, a name of the operating system or of a database, a file of another project, a name that the text says was removed or replaced, a word of under four letters, or no time left |

Types are read without a parser. In Rust, Python, TypeScript, JavaScript, Go and Java a missing
method can be called wrong. In Kotlin, Swift, C, C++, C#, PHP, Scala, Dart and Ruby the answer is
"cannot tell" when the name stands somewhere else in the repository.

The app shows one quiet line under the finding, "Not found in this version: `check_amount()`",
and how many names were checked under the verdict. The list of reviews has the total over all
reviews, so you can see how often it happens.

This is **for you, not for the model**. Nothing is sent back to it, and no finding is dropped
or changed. "Not found" can have a good reason: a finding may say that something is missing. At
most 40 names are checked per text, and six seconds per turn are spent on it. When a text has
more than 40, the line says how many nobody looked at, and so do the numbers under the verdict and
the total over all reviews. Reviews from before this version do not say it.

## Limits, with the numbers

Measured on 2026-12-20 on Argus's own source and on open-source repositories
([hindsight](https://github.com/vectorize-io/hindsight),
[headroom](https://github.com/chopratejas/headroom) and others).

**The graph**

- *Certain* calls: a first sample had 0 wrong ones of 75, and it was too small. A review then found a
  fault it had missed: a bare name was linked to the function of that name in the same file, also
  when it was a parameter, a local value or an import. That is repaired. It took away or lowered 298
  certain links in the repositories it was checked on; 60 of them were read by hand, 45 were wrong
  and 15 had been right. In a new sample of 92 certain calls in four repositories (Python,
  TypeScript, JavaScript, Go and Rust), read by a reader that had not written the rules, 1 was
  wrong, 1.1% (95% interval 0.2% to 5.9%). It was one of 686 of its kind: a Python module was taken from an
  old copy among the tests. That is repaired too. A module that is in several places counts only
  when its folder is the one of the importing file, one above it, or a `src` beside those.
- *Maybe* links: 13 of 180 guessed calls that were read by hand are wrong, 7.2% (95% interval
  4.3% to 12.0%). Before this work it was 74 of 180, 41%. None of the 106 right ones in that
  sample was lost. One reader judged them, in three repositories; Java, C# and PHP were not in it.
- **3% to 40% of the calls to a name of the repository have no known target**: graphify 3%, rtk 14%,
  headroom 15%, graphiti 21%, hindsight 22%, token-optimizer 36%, Argus itself 36%, omnigraph 40%.
  This is why answers say "at least".
- Python's search path is not known. A module that a script only finds because it changes
  `sys.path` has no link, or a guessed one, when the repository has it in several places.
- **What a call on an object leads to.** In Java, Kotlin, C#, Go, Python, TypeScript, JavaScript and
  Rust, Argus reads the type where the source writes it: a field, a parameter, a variable, what a
  function returns (`mapper.map(x)` with `private final OwnerMapper mapper`). It follows fields and
  results step by step, and bases. Such a link is *certain* when each step is written, and a *maybe*
  when a type was found only by its name. Behind an interface with one implementation, the call
  leads to the method of the interface, and as a *maybe* to the one that runs.
  On 22 projects that were not looked at while the rules were written (1,138 calls listed by reading
  their code), 881 calls are found, 696 of them as certain; 2 lead to a wrong function, and 36 of 390
  calls into a library are linked to a function of the repository all the same (0.3.0).
  Not followed: a type that only the compiler works out (the element of a list in a loop,
  `if let Some(found)`, a lambda's parameter), what a library's function returns, reflection,
  generated code (Lombok, macros), and a dependency container that picks one of two
  implementations. In Python and TypeScript a call on an object whose class lacks the method
  is left out, also where an attribute holds a function (a field `ops: Ops` set to functions):
  the old guess by name was sometimes right there. In Rust a type that another module hands on
  (`pub use X as Y`) and a method reached through `Deref` are a *maybe* by name. A function written
  more than once under one name (overloads, several `impl From`, `cfg` variants) is a *maybe*,
  since which one runs is not worked out. Inside Kotlin's `apply`, `with` and `run`, a bare name
  or `this` gets no link.
- Go: a call through a package is certain when the import and `go.mod` (`module`, `replace` with a
  folder that has its own `go.mod`) lead to a folder of the repository that defines the name once.
  A package of the standard library (the list of Go 1.27.4) or of another repository is never a
  function here. Which modules are built together is worked out as `go` does it in the folder of
  the file's module: the nearest `go.work` at or above that folder joins the modules that its
  `use` lines name, in their order, when it names this one. Every module of that build whose path
  is in front of the import is looked at. A package that two of them hold is not certain, and a
  folder with a `go.mod` of its own belongs to that module, not to the one above it. The `replace`
  lines are taken in `go`'s order: those of the `go.work` first, then those of its modules in the
  order of the `use` lines, where the last module with a line wins; of each file, a line for the
  selected version goes before one for every version. The selected version is the newest that the
  main modules require and that the modules they take from folders of the repository ask for
  (`go`'s selection, as far as the repository shows it). A path that no main module requires is
  not in the build; below Go 1.17, without a `go.work`, a path that a module of the build requires
  is in it too. A package with `internal` in its path is only certain for code below the folder in
  front of `internal`. Versions of Go and of modules are compared as `go` compares them (`1.22` is
  older than `1.22.0`; prereleases; `+incompatible`).
  Nothing in a module is certain where `go` refuses to build it. `go.mod` and `go.work` are read
  with `go`'s own rules for words, quotes, comments and blocks, and three kinds of refusal are told
  apart: what `go` refuses of every module (a character it cannot print, a requirement whose path
  ends in `/v1` or whose version does not fit the `/vN` or gopkg.in `.vN` of its path); what it
  refuses only of a module it runs in (an unknown word or block, a version that is not written
  exactly, a `retract` line it cannot read or whose version does not fit the module's path, a
  module on the right of a `replace` line whose version does not fit its path, a `go.mod` without
  a `module` line, a module or `tool` path that `go` refuses, `go` or `toolchain` as the path, a
  `gopkg.in` version in the old `-gopkgin-` form, which `go` reads otherwise there); and what it
  refuses only when it runs in the module without a `go.work`: a requirement of `go` or
  `toolchain`, a `godebug` setting (unknown, removed and set to its old
  value, or `default` newer than Go 1.27.4), a `go` line it can read but not compare
  (`1.22.0rc1`), and a `toolchain` line it would drop (`default`, older than Go 1.21, or the
  version of the `go` line). A `(` in the middle of a line is a word of it, as in `go`. A `go.mod`
  or `go.work` written in UTF-16 is one that `go` cannot read at all. A workspace is
  refused where its `go.work` has a line `go` refuses; does not name the module; names a folder
  twice, one that is not a module of the repository (an absolute folder included), or two modules
  with one path; replaces one of its modules at every version; says an older Go than one of its
  modules of Go 1.21 or later; or where its modules take one path from two places, or a later
  module replaces some version that the graph has with something else (also a version that a
  dependency of a workspace module requires); or where one folder serves two paths of the build
  (a folder of a `go.mod` line written from the `go.work`, `./lib`, as `go` writes it). Where `go`
  reads the graph (in a workspace, or below Go 1.17), a module of it in a folder outside of the
  repository makes nothing certain, as its `go.mod` is not read here. Relative folders of
  `replace` lines are compared from the root of the repository, as `go` joins them, also outside
  of it. A workspace module may exclude what it requires: `go` then drops it without a word. What a main module excludes is dropped from every `go.mod`
  of the build. A version of a main module that a `replace` line takes from a folder counts with
  what that folder's `go.mod` requires. A module without a `go.work` is refused where it requires
  one path in two versions, excludes the version it requires, or where a module it takes from the
  repository needs a newer Go from 1.21 on, or a newer version of something it requires (`go` asks
  to update `go.mod` first). An import path that `go` refuses (`..`, an empty part, a name that
  Windows keeps such as `aux`, `~1`, a space, `std` or `all`, a part that starts with a sign such
  as `+` or `-`, a path in a `vendor` folder, `go`, `type` and `C`) is not certain, nor one that may
  also be a folder that comes with Go (in another case, as `Html/template`, or its test data). A
  folder is only certain where `go` can import it in every setting where it builds the file that
  imports it: on Linux, macOS and Windows on amd64 and arm64, with cgo on and off. Build
  constraints are read as `go` reads them (`//go:build` with its errors, the old `// +build` lines
  in front of the last blank line before the package line, a system or an architecture in the file
  name, a mark of the byte order in front); on each setting the files left must name one package,
  not `main`, and a test's `package x_test` counts as `x`. `go` reads the head of every
  file (the package line and the imports) before its name or constraint, and refuses the
  package, on every system, for one it cannot read: no package line, a NUL byte, bytes that are
  no UTF-8, a mark of the byte order further in, a form feed, an import path it refuses, or two
  `//go:build` lines. The head is read here as `go` reads it. `go` also refuses the package where
  it cannot read a constraint, where a test uses cgo, where a file is binary-only, where it cannot
  read a `#cgo` line (with cgo on or off), where two file names differ only in case, or where a
  file's name starts with a sign such as `-` (C, C++, Objective-C and header files included). With
  cgo off a file that uses cgo only gives its package name, and `go` drops C, C++ and
  Objective-C code; with cgo on such code makes it refuse the package where no file uses cgo
  (taken as built everywhere, as its name and constraints are not read here). A `goexperiment`
  tag depends on how `go` is set up, and `go` takes letters and digits of any language in a
  `//go:build` tag, which this does not know, so a file with either is not certain. Where cgo is
  on, flags of `#cgo` lines other than a few common ones may be refused when `go` builds, and a
  folder that `${SRCDIR}` names may not be fit, so neither is certain. A file that embeds files
  (`//go:embed`) is not certain where it is built: `go` refuses a pattern that matches no file. Files whose names start with `_` or `.` and files of the package
  `documentation` do not count, before cgo is looked at. A `Go.mod` in another case is a module where the disk ignores case, so nothing below it is
  certain. A `go.mod` and a `go.work` that a `.gitignore` leaves out are read, as `go` reads them. A call into another module of the repository that the build does not join
  stays a *maybe*, as that module may also be taken from where it is published. The same folder is
  where a type named after a package (`store.Store`) is looked up. Where no `go.mod` covers a
  file, where the module's path starts is guessed from the imports, as in 0.2.0; a folder that
  only the last part of a path fits is then a *maybe*. Not read: a `vendor` folder (`go` then
  builds from it), what modules from outside the repository require (they can raise a version
  further), `go.sum`, a folder in a `use` line that is a symbolic link, Go files that a
  `.gitignore` leaves out (`go` builds them), files that Argus does not index (generated `.pb.go`
  files, assembly files, an `.m` file that looks like MATLAB, folders it skips such as `build`),
  tags given with `-tags`,
  and settings of Go newer than 1.27.4. A name defined once per system in files for different
  systems stays a *maybe*.
- Calls to very common names (`get`, `run`) and to names of the standard library (`unwrap`,
  `forEach`) on an object of unknown type are not in the graph. The answer about such a name
  says so.
- Python and JavaScript never call each other by name. What links them is an endpoint, a
  queue or a table. Such a link is a *maybe*, because an address is matched by its path.
- Tables, queues and endpoints are read in Python, TypeScript, JavaScript, Rust, Go, Java, Kotlin
  and C#, for the frameworks the readers know. In the other languages there are calls and
  definitions.
- Which table a line of code means is certain only when its own service, or a folder that holds
  nothing but the database, describes it. A table of another service is a *maybe*, also when it is
  the only one of that name.
- Routes are read where code declares them in the way of a framework the readers know. Python:
  decorators as FastAPI and Flask have them (`@app.get`, `@app.route`, `@app.api_route`),
  `app.add_api_route(path, handler)`, and `Route(path, handler)` of Starlette in a list or a `Mount`.
  TypeScript and JavaScript: Express (`app.get(path, handler)`, `router.route(path)`) and NestJS
  controllers. Rust: axum, actix-web, poem and rocket. Go: net/http, gin, echo, fiber, chi and
  gorilla/mux. Java and Kotlin: Spring, JAX-RS, Micronaut and Ktor. C#: ASP.NET controllers,
  minimal APIs and FastEndpoints. A route that is declared in another way (`@mcp.custom_route`, a
  table of paths) is not in the graph. Answers that list endpoints say so.
- **Next.js and SvelteKit** make a route from the folder of a file. Read are `app/**/route.ts`
  (one route for each exported method), `pages/api/**` (the default export, for any method) and
  `src/routes/**/+server.ts`, with groups, slots, private folders, `[id]`, `[...path]` (written
  `{...}`, one part or more) and `basePath`. The folders count only in a project of the framework:
  its `package.json` names it, or its settings file is there, or there is no `package.json` and the
  file imports the framework. When the `package.json` stands further out, or does not name what the
  file imports, the route is a *maybe*, and so it is when `basePath` is worked out when the program
  runs. The handler is the exported function, or the function that it is another name of, also one
  that a module, an object or a class holds (`export const GET = books.list`). An export that is a
  text, a number, an object or a list is no route. With a wrapper (`withRole(createBook, ADMIN)`) the
  handler is the exported name, and `createBook` is a *maybe* when it is the only function among the
  names; of two functions none is named. A file imported by `@/` is looked for in the project and its
  `src`, as a *maybe*: `tsconfig.json` is not read.
  Not read: pages (`page.tsx`), server actions (`"use server"`), middleware, `rewrites()` and
  `redirects()`, metadata files (`sitemap.ts`), folders whose name begins with a dot
  (`app/.well-known`) and those that are never indexed (`app/api/build`, `app/api/dist`), files that
  end with `.mts`, a method of an object that `new` makes, and that `GET` also answers `HEAD`.
- **Which endpoint a request goes to** is told by its path, so it is a *maybe* at most. A path without
  a host (`/api/books`) goes to the Next.js or SvelteKit project it is written in. When that has no
  such route, a service of the repository can be meant (a *maybe*), but another Next.js or SvelteKit
  project only leaves the request open, unless the path begins with the `basePath` of that. A path
  behind a variable that is called like the base path (`BASE_PATH`, `basePath`, `base` in SvelteKit)
  gets the `basePath` of its project. From code that several projects share, a route that two of them
  have stays open. A route that names the path comes before `{...}`. An address on the internet
  (`https://maps.example.com/api/books`) stays open when the path fits, and never goes to a `{...}`.
  Hosts without a dot, numbers, `localhost`, `.local`, `.internal` and `.test` can be the repository.
- **Requests** are read where the address is written in the call: `fetch`, axios, got, ky and
  superagent, and the key of `useSWR`. One whose address comes from a variable of another file or from
  a function, one that goes through a function of the project (`api("/api/books")`), and everything in
  `.svelte`, `.vue` and `.astro` files is not in the graph. "The graph knows no caller" is then no
  proof that there is none, and the answer says so.
- In Rust the route can stand above the handler (`#[utoipa::path(get, path = "/books")]`). It is a
  route where a router of utoipa-axum names the handler (`routes!(list_books)`), with the prefixes of
  `nest` and `context_path`, also through several files. While other handlers are named and one is
  not, nothing is said about that one. When no router is found, the path is a *maybe*, as written.
- In Python a route has the prefixes of `include_router`, `register_blueprint`, `app.mount` and
  `Mount`, also through several files, through a function that makes the application
  (`app.mount("/v1", create_v1())`) or is given it (`add_routes(v1)`), and, as a *maybe*, through a loop
  over a written list of routers or modules and through a class that holds the router. A `url_prefix`
  of `register_blueprint` takes the place of the one that the blueprint has itself. An `APIRouter` or a
  `Blueprint` serves nothing alone: while nothing is seen to put it into an application, its path is a
  *maybe*, as written. A `StaticFiles` mount is no route, and `root_path` changes none.
- A route that only a test registers is not what the program calls. When a test registers the path of a
  URL that names a host on the internet, nothing is said about which of the two the program means.
- A `pub use` in Rust and the names of other crates are not followed. A router that is mounted
  through one of them keeps its routes as they are written, without the prefix, and they are a
  *maybe*. So is the route of a function that builds a router and that nobody calls, in a program
  where the other routers are followed from `main`.
- In Go, the fields that a query of GORM names lead to their tables (`Preload("Author.Person")`,
  `Joins("Author")`, `clause.Associations`, `Association("Tags")`), also when the models are in other
  packages, and to the table between them (`many2many`). A field whose type the reader cannot tell
  apart from a column (it says so in "could not be read") leads nowhere, and so does a name that is
  put in when the program runs. Adding to an association is a change of the table that says which rows
  belong together. That GORM also saves new rows of the other table then is not in the graph.
- In C#, the properties that a query of Entity Framework names lead to their tables: in `Include` and
  `ThenInclude`, in the lambdas of the query up to the call that ends it or makes other rows of it
  (`Where(o => o.Buyer.Name == name)`), in the clauses of a query
  (`from o in context.Orders where o.Buyer.Name == name select o`), and in
  `Entry(order).Collection(...)` and `.Reference(...)` when they are loaded. These links are guesses:
  the name of a class can be there more than once. A property that is read later, from a row that is
  already in memory, has no link.
- `IdentityDbContext<AppUser>` gives the tables that ASP.NET Core Identity names by itself
  (`AspNetUsers`), until `ToTable` names another one. A call of `UserManager` that only looks at the
  user it gets has no link.
- A query whose table name is put in when the program runs (`SELECT * FROM {name}`) has no link.
  Answers about tables count such queries and say "at least".
- In Rust, a link is certain when the SQL goes to one of the database crates the reader knows (sqlx,
  rusqlite, tokio-postgres, diesel and others), directly or through a function of the same file that
  hands it on. Given to any other function that is called like one that runs SQL (`execute`,
  `query_one`, `run_sql`), or to a crate it does not know, it is a *maybe*: nobody sees which database
  that is. A query in small letters (`select title from books`) can be English there, so it counts only
  when a file describes the table. A function of the same file that runs nothing gives no link, and
  neither does one with another name (`log`, `parse_sql`); in a file that uses one of those crates
  both are a *maybe*.
- In Rust, a table name that goes through a helper (`FROM {}` with `self.table("books")`), a field
  (also one of a struct that holds the names of all tables), a loop over a written list or a function
  of the same file that returns the query is a *maybe*, and only when a file describes a table of that
  name. SQL that a macro of the same file writes is read when the macro has one rule. A helper of the
  same file is read: `history("books")` can make `books_history`. One of another file counts only when
  its name says that it makes the name of a table (`table`, `quote_ident`). A schema that a constant or
  a variable holds is put in front of the table. One that is known only when the program runs
  (`FROM {schema}.loans`) makes it a *maybe*.
- In Python, a link is certain when the SQL goes to a method that is named as one of a database library
  (`cur.execute`) and the file imports such a library or some file describes the table. A name that
  many things have (`run`, `get`, `text`) needs the import, unless it is called on a connection
  (`db.run`) or a method of the same class. Given to a function that is called like one that runs SQL
  (`execute_with_retry(conn, "...")`) it is a *maybe*; one with another name (`parse_sql`, `load`) gives
  no link, and neither does the text of a log line or an error.
- In Python, a table name that goes through a call with one string (`f"UPDATE {table('books')} ..."`,
  also with `.format`, `%` and `+`), a field, a loop over a written list, a value of an `Enum`,
  `sql.Identifier(...)` of psycopg or a function of the same file that returns the query is a *maybe*,
  and only when a file describes a table of that name. So is a table behind a schema that is put in
  (`FROM {schema}.loans`). A name that a function is given as a parameter, or that is imported from
  another file, is not followed.
- `CREATE TABLE` in a string of Python, TypeScript or JavaScript makes a table, also when nothing in
  the file runs it, because another file can. Only what is compared, printed or the message of an error
  is left out. So a statement that is an example for a model is listed as a table.

**The answers**

- 138 questions were written before the answers were looked at, about two open-source
  repositories. At the first try 132 were right, 5 left something out without saying so, and 1
  said something false. All six were fixed. Two reviews then found more: numbers that counted names in
  place of things, "all of them are in tests" beside production callers, a certain link between
  two services that only share a table name. So 138 right ones were no proof, and they were not
  judged by hand again after these repairs.
- What is checked by a script now: 437 questions of every form on four repositories (rtk, graphiti,
  token-optimizer, headroom), each number of a headline held against the rows under it. 0 answers
  differ; before the repairs it was 35. In 25 places the rows are too many to list and the answer
  says so. This shows that an answer agrees with itself, not that the graph is right.
- Not found: a table whose name a helper function puts together (it is listed as *unknown*), but for
  the cases in Rust and Python named above; an endpoint behind two missing links; a package that is
  only started as a command.

**The claims**

- A name alone counts as found when the word is in the files; it may stand only in a comment or a
  test. The same is true of `basket.total` on a variable: nobody checks what type the variable has.
- Commit messages of an open-source project ([rtk](https://github.com/rtk-ai/rtk)) name 1,093
  things that were checked, and 10 were "not found" (0.9%). Before the last change 8 of 10 such
  names stood in a text that was right all the same: files kept outside git, a file of another tool.
- With the documents of nine projects it was 785 of 24,848 (3.2%). Most of these texts are right:
  they name other people's libraries, or plans. Read "not found" as a hint.
- In 120 sentences about two repositories, none of the 60 true ones was flagged at the first try.
  Of 60 invented names 53 were "not found", 7 could not be told and none was confirmed. Before
  that change 10 of the 60 were confirmed.
- It has **not** been measured on real reviews yet. Wrong *reasoning* about names that do
  exist is not caught at all.

**Tokens**

- The text of the graph tools' answers got shorter in the same change, with the same facts. That
  says nothing about a whole session: these answers are a very small part of what is sent.

## Where the ideas come from

From [onto-intelli](PRIOR_ART.md#2026-12-20-onto-intelli-ideas-for-correct-answers), an
ontology engine for companies by the author of Argus. Four ideas were taken, and written new
for code on LadybugDB; no code was copied and it is not a dependency:

- answer simple questions from the graph, without a model;
- derive facts by a small number of fixed rules;
- every derived fact carries its premises, and can be checked line by line;
- claims of a model are checked against what is known.

## What was left out, and why

| Left out | Why |
|---|---|
| The whole engine, or a language for rules | Its vocabulary is about people, teams and data. It has no rules for code and leaves out functions and calls. Five fixed rules are enough |
| Storing derived facts | They would go out of date, and one wrong guess would spread through all of them |
| The proxy answering Codex in the model's place | A wrong answer would replace the model's work without you seeing it. In a trial, 3 of the 5 messages that were picked as simple questions were none |
| New tools for Codex, or a map of the repository in every prompt | Each adds tokens to every request. A published study with Codex found 34% to 50% higher cost with such files and no reliable gain |
| "Nothing calls this", lists of unused code | With 3% to 40% of the calls without a target that cannot be known |
| Sending claims that were not found back to the model | It costs a turn, and the check can be wrong. First it is counted how often it happens |
| A number for "tokens saved" | It would rest on an assumed constant, not on a measurement |

The study behind these choices is in [PRIOR_ART.md](PRIOR_ART.md#2026-12-20-onto-intelli-ideas-for-correct-answers).

## Where it is in the code

| File | What it does |
|---|---|
| `argus-retrieve/src/ontology.rs` | The relations, the rules, derived facts and their check |
| `argus-retrieve/src/ask.rs`, `ask/` | The question forms and one answer per form |
| `argus-retrieve/src/names.rs` | What a name can stand for |
| `argus-retrieve/src/schema.rs` | What is known about the tables, as text |
| `argus-index/src/cypher.rs` | Cypher and Kuzu: which labels a query reads and writes, and what its schema statements say |
| `argus-retrieve/src/same.rs`, `same/` | Code that exists already: the rule, what is left out, the text |
| `argus-index/src/wording.rs`, `wording/` | A function as a row of words, in every language with functions |
| `argus-agent/src/repeats.rs` | The candidates for the Reviewer |
| `argus-store/src/databases.rs` | The databases and their tables, stored so that they read back exactly |
| `argus-store/src/sites.rs` | Calls as the source has them, also those without a target |
| `argus-resolve/src/dropped.rs`, `reach.rs` | Which calls are not matched by their name alone |
| `argus-agent/src/claims.rs`, `claims/` | The check of what a review names |
| `argus-cli/src/ask.rs` | `argus ask` |
| `argus-cli/src/schema.rs` | `argus schema` |
| `argus-cli/src/same.rs` | `argus same` |
| `desktop/src/ui/ask.rs`, `ui/reviewer/claims.rs` | Both in the app |
