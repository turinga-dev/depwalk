# How depwalk works

Three pictures: the path from a project's sources to an answer, the kinds of node and edge in the graph, and one question answered on a small graph.

## From sources to answers

`depwalk build` reads the sources once and writes a snapshot. Each query loads the snapshot into memory and answers from it. `find` is the exception: it reads the documents at the moment of the question.

```mermaid
flowchart LR
    subgraph sources["Sources the project already has"]
        issues["GitHub issues<br/>labelled task"]
        code["Go, Dart and proto files"]
        sql["SQL migrations<br/>and query files"]
        docs["Specification documents<br/>(.md)"]
    end

    toml[/"depwalk.toml<br/>which issues are tasks,<br/>which lines make edges"/]

    subgraph build["depwalk build: deterministic readers, no model"]
        r1["task reader<br/>After, Hold, May touch"]
        r2["import reader<br/>import section only"]
        r3["migration and query reader"]
        r4["cite reader<br/>definitions and mentions"]
    end

    snap[("Snapshot<br/>.depwalk/graph.json")]
    warn["Warnings:<br/>what could not be read"]

    subgraph ask["Queries: in memory, milliseconds"]
        deps["deps"]
        blocks["blocks"]
        blockers["blockers"]
        impact["impact"]
    end

    find["find<br/>reads documents directly"]

    issues -- "gh issue list" --> r1
    code --> r2
    sql --> r3
    docs --> r4
    toml -.-> build
    r1 & r2 & r3 & r4 --> snap
    build --> warn
    snap --> deps & blocks & blockers & impact
    docs --> find
```

The task part of the snapshot is re-read when it is older than `max_age_minutes`. The code part is rebuilt whenever a source file changes, so `impact` always matches the checkout.

## What is in the graph

Level one holds tasks and what they wait on. Level two adds the code, the database and the specifications. A task joins the code through its **May touch** line.

```mermaid
flowchart TB
    subgraph l1["Level one: tasks"]
        task["Task<br/>#214"]
        task2["Task<br/>#212"]
        hold["External hold<br/>hold:D-7"]
    end

    subgraph l2["Level two: code, database, specifications"]
        pkg["Package or file<br/>Go package, Dart file"]
        proto["Proto file<br/>services and calls"]
        gen["Generated code"]
        table["Table"]
        fn["Database function<br/>function:name"]
        queries["Query file"]
        spec["Specification entry<br/>R-12, a screen"]
        doc["Document"]
    end

    task -- "After" --> task2
    task2 -- "Hold" --> hold
    task -- "May touch" --> pkg
    pkg -- "import" --> gen
    gen -- "header comment" --> proto
    gen -- "header comment" --> queries
    queries -- "FROM, JOIN, INTO, UPDATE" --> table
    queries -- "calls" --> fn
    fn -- "body reads" --> table
    pkg -. "mentions" .-> spec
    task -. "mentions" .-> spec
    doc -. "mentions" .-> spec
```

An arrow points from the thing that depends to the thing it depends on. Solid edges are exact: an import or a reference is written in the source or it is not. Dotted edges are mentions: they say two things belong together, so they are followed one step and no further.

`deps` follows the arrows forward to the root cause. `blocks` and `impact` follow them backward to everything that would feel a change.

## One question, answered

`depwalk impact orders` on a small project: a change to the `orders` table reaches the queries that use it, the code sqlc generated from them, the packages that import that code, and the open tasks that may touch any of it.

```mermaid
flowchart RL
    t[("orders<br/>table")]
    q["backend/db/orders.sql<br/>query file"]
    g["backend/db/gen<br/>generated package"]
    p1["backend/checkout<br/>imports gen"]
    p2["backend/api<br/>imports checkout"]
    k1["#212 ben<br/>May touch backend/checkout"]
    k2["#214 ana<br/>May touch backend/api"]

    q -- "FROM orders" --> t
    g -- "// source: orders.sql" --> q
    p1 -- "import" --> g
    p2 -- "import" --> p1
    k1 -- "May touch" --> p1
    k2 -- "May touch" --> p2

    classDef changed fill:#fde2e1,stroke:#c0392b
    classDef task fill:#e3eefc,stroke:#2c6db5
    class t changed
    class k1,k2 task
```

The answer lists the three code nodes as users of the table, direct and further down, and the two tasks as open work that may change code using it.
