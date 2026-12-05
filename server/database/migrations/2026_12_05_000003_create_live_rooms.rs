use laravel::db::AnyTransaction;

/// Live rooms: lets two server instances (blue/green deploys) share room codes, and lets a room
/// be restored at the start of its current hole if the instance that ran it died.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE live_rooms (
            code TEXT PRIMARY KEY,
            instance TEXT NOT NULL,
            heartbeat_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            snapshot JSONB
        )",
    )
    .statement()
    .await?;
    Ok(())
}
