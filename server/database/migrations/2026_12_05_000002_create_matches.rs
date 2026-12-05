use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE tournaments (
            id BIGSERIAL PRIMARY KEY,
            code TEXT NOT NULL,
            name TEXT NOT NULL,
            owner_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            rounds INT NOT NULL,
            rounds_played INT NOT NULL DEFAULT 0,
            elimination BOOLEAN NOT NULL DEFAULT false,
            settings JSONB NOT NULL,
            status TEXT NOT NULL DEFAULT 'open',
            winner_id BIGINT REFERENCES users(id) ON DELETE SET NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            finished_at TIMESTAMPTZ
        )",
    )
    .statement()
    .await?;
    tx.query("CREATE UNIQUE INDEX tournaments_open_code ON tournaments (code) WHERE status <> 'finished'").statement().await?;
    tx.query(
        "CREATE TABLE tournament_players (
            tournament_id BIGINT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
            user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            points INT NOT NULL DEFAULT 0,
            wins INT NOT NULL DEFAULT 0,
            strokes INT NOT NULL DEFAULT 0,
            eliminated_round INT,
            joined_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            PRIMARY KEY (tournament_id, user_id)
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE matches (
            id BIGSERIAL PRIMARY KEY,
            room_code TEXT NOT NULL,
            tournament_id BIGINT REFERENCES tournaments(id) ON DELETE SET NULL,
            tournament_round INT,
            holes INT NOT NULL,
            settings JSONB NOT NULL,
            course JSONB NOT NULL,
            started_at TIMESTAMPTZ NOT NULL,
            ended_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE match_players (
            match_id BIGINT NOT NULL REFERENCES matches(id) ON DELETE CASCADE,
            user_id BIGINT REFERENCES users(id) ON DELETE SET NULL,
            name TEXT NOT NULL,
            color TEXT NOT NULL,
            is_bot BOOLEAN NOT NULL DEFAULT false,
            place INT NOT NULL,
            points INT NOT NULL,
            strokes INT NOT NULL,
            holes_in_one INT NOT NULL DEFAULT 0,
            powerups_used INT NOT NULL DEFAULT 0,
            per_hole JSONB NOT NULL,
            xp_gained INT NOT NULL DEFAULT 0
        )",
    )
    .statement()
    .await?;
    tx.query("CREATE INDEX match_players_user ON match_players (user_id, match_id DESC)").statement().await?;
    tx.query("CREATE INDEX matches_tournament ON matches (tournament_id)").statement().await?;
    Ok(())
}
