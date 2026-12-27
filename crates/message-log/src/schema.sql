-- The log's tables. Kept as they are on the coordinator, one database per computer copied.
-- `rev` is one counter for `chat`, `row` and `gone` together: what a follower asks after.

CREATE TABLE log (
    rev INTEGER NOT NULL             -- the newest change
);

-- Every opening that wrote, and the newest change before it: an older database put back in this
-- one's place lacks the later ones, or has them begin elsewhere.
CREATE TABLE epoch (
    no    INTEGER PRIMARY KEY,
    id    TEXT NOT NULL UNIQUE,
    began INTEGER NOT NULL
);

CREATE TABLE chat (
    no           INTEGER PRIMARY KEY AUTOINCREMENT,  -- this database's own; never copied
    id           TEXT NOT NULL UNIQUE,
    rev          INTEGER NOT NULL UNIQUE,
    home         TEXT NOT NULL,
    term         INTEGER NOT NULL,
    harness      TEXT NOT NULL,
    conversation TEXT,
    project      TEXT,
    title        TEXT,
    created_ms   INTEGER NOT NULL,
    read_n       INTEGER NOT NULL,
    muted        INTEGER NOT NULL,
    moved_from   TEXT
);

CREATE TABLE row (
    id      INTEGER PRIMARY KEY,     -- this database's own; never copied
    chat    INTEGER NOT NULL,        -- chat.no
    key     INTEGER NOT NULL,        -- the row's name in its chat, in the order rows came
    n       INTEGER,                 -- its place in the chat; none while a message waits
    rev     INTEGER NOT NULL UNIQUE,
    kind    TEXT NOT NULL,
    state   TEXT,                    -- messages only
    why     TEXT,
    sender  TEXT,
    at_ms   INTEGER NOT NULL,
    about   INTEGER,                 -- the key of the row it replies to or answers
    source  TEXT,                    -- the harness's own id of it, and which part of that
    part    INTEGER,
    request TEXT,                    -- the id the sending device made
    erased  INTEGER NOT NULL DEFAULT 0,
    text    TEXT NOT NULL,
    data    TEXT,
    UNIQUE (chat, key),
    UNIQUE (chat, n),
    UNIQUE (chat, source, part),
    UNIQUE (chat, request)
);

-- Pictures, voice and documents: the bytes are in `files/HASH` beside the database.
CREATE TABLE file (
    hash TEXT PRIMARY KEY,
    size INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE row_file (
    chat  INTEGER NOT NULL,
    key   INTEGER NOT NULL,
    place INTEGER NOT NULL,
    hash  TEXT NOT NULL,
    type  TEXT NOT NULL,
    PRIMARY KEY (chat, key, place)
) WITHOUT ROWID;
CREATE INDEX row_file_hash ON row_file (hash);

-- Files that were here before this database was, as after a damaged one was replaced. They stay
-- until a row that named one is deleted, or the session files were read back in.
CREATE TABLE found_file (
    hash TEXT PRIMARY KEY
) WITHOUT ROWID;

-- How far each session file has been read into the log. This computer's own; never copied.
CREATE TABLE session_file (
    chat    INTEGER NOT NULL,
    path    TEXT NOT NULL,
    read_to INTEGER NOT NULL,
    mark    INTEGER NOT NULL,        -- its reader's, of what is there before: a file written anew has another
    PRIMARY KEY (chat, path)
) WITHOUT ROWID;

-- Deleted chats: the ids alone. The chat's own never comes back; by the conversation's, whoever
-- reads session files in knows one that was deleted.
CREATE TABLE gone (
    id           TEXT PRIMARY KEY,
    rev          INTEGER NOT NULL UNIQUE,
    harness      TEXT,
    conversation TEXT,
    left         INTEGER             -- its chat.no while rows of it are still to be removed
) WITHOUT ROWID;
CREATE INDEX gone_conversation ON gone (conversation, harness);
