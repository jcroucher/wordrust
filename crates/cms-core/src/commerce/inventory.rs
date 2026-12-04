//! Stock (`commerce_inventory`), per variant. A variant with no row isn't
//! tracked: there's always enough.
//!
//! Placing an order **reserves** its quantities, in the same transaction;
//! paying for it **commits** them (on hand and reserved both go down);
//! cancelling or letting it lapse **releases** them. Under the `deny` policy
//! the table's check (`reserved <= on_hand`) is what stops two checkouts
//! taking the last one: the second reservation fails, and so does its order.
//!
//! Every change is a row in `commerce_inventory_movements`. Order-driven
//! changes carry an idempotency key (`reserve:<order>:<variant>`, …), and a
//! change whose key is already recorded is skipped, so a replayed webhook
//! can't commit stock twice.

use serde::Serialize;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::error::{ApiError, pg_constraint};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stock {
    pub variant: Uuid,
    pub on_hand: i32,
    pub reserved: i32,
    pub policy: String,
    pub low_stock: Option<i32>,
}

impl Stock {
    /// What can still be bought (`None`: no limit).
    pub fn available(&self) -> Option<i32> {
        (self.policy == "deny").then(|| (self.on_hand - self.reserved).max(0))
    }
}

pub async fn get(conn: &mut PgConnection, variants: &[Uuid]) -> sqlx::Result<Vec<Stock>> {
    let rows = sqlx::query(
        "SELECT variant_id, on_hand, reserved, policy, low_stock FROM commerce_inventory
          WHERE variant_id = ANY($1)",
    )
    .bind(variants)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Stock {
            variant: r.get("variant_id"),
            on_hand: r.get("on_hand"),
            reserved: r.get("reserved"),
            policy: r.get("policy"),
            low_stock: r.get("low_stock"),
        })
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Reserve,
    Commit,
    Release,
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Reserve => "reserve",
            Op::Commit => "commit",
            Op::Release => "release",
        }
    }

    /// (on hand, reserved) change for `qty`.
    fn deltas(self, qty: i32) -> (i32, i32) {
        match self {
            Op::Reserve => (0, qty),
            Op::Commit => (-qty, -qty),
            Op::Release => (0, -qty),
        }
    }
}

/// Applies `op` to an order's lines (`(variant, qty)`), once per order and
/// variant. A reservation that would take more than there is fails with
/// `out_of_stock`, naming the variant.
pub async fn apply(
    conn: &mut PgConnection,
    order: Uuid,
    op: Op,
    lines: &[(Uuid, u32)],
) -> Result<(), ApiError> {
    for &(variant, qty) in lines {
        let qty = i32::try_from(qty).map_err(|_| ApiError::bad_request("That's too many."))?;
        let tracked: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM commerce_inventory WHERE variant_id = $1 FOR UPDATE")
                .bind(variant)
                .fetch_optional(&mut *conn)
                .await?;
        if tracked.is_none() {
            continue;
        }
        let (on_hand, reserved) = op.deltas(qty);
        let key = format!("{}:{order}:{variant}", op.name());
        let recorded = sqlx::query(
            "INSERT INTO commerce_inventory_movements
               (id, variant_id, on_hand_delta, reserved_delta, reason, order_id, idempotency_key)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (idempotency_key) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(variant)
        .bind(on_hand)
        .bind(reserved)
        .bind(op.name())
        .bind(order)
        .bind(&key)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if recorded == 0 {
            continue;
        }
        let res = sqlx::query(
            "UPDATE commerce_inventory SET on_hand = on_hand + $2,
                    reserved = GREATEST(reserved + $3, 0), updated_at = now()
              WHERE variant_id = $1",
        )
        .bind(variant)
        .bind(on_hand)
        .bind(reserved)
        .execute(&mut *conn)
        .await;
        if let Err(e) = res {
            if pg_constraint(&e).is_some() {
                return Err(ApiError::with_code(
                    axum::http::StatusCode::CONFLICT,
                    "out_of_stock".into(),
                    format!("Not enough left of {variant}."),
                ));
            }
            return Err(e.into());
        }
    }
    Ok(())
}

/// Sets a variant's stock by hand (`None` stops tracking it). Recorded as a
/// movement by `actor`.
pub async fn set(
    conn: &mut PgConnection,
    variant: Uuid,
    stock: Option<(i32, &str, Option<i32>)>,
    actor: Option<Uuid>,
) -> Result<Option<Stock>, ApiError> {
    let Some((on_hand, policy, low_stock)) = stock else {
        sqlx::query("DELETE FROM commerce_inventory WHERE variant_id = $1")
            .bind(variant)
            .execute(&mut *conn)
            .await?;
        return Ok(None);
    };
    if !matches!(policy, "deny" | "allow_backorder") {
        return Err(ApiError::field("policy", "Choose deny or allow_backorder."));
    }
    let before: Option<i32> = sqlx::query_scalar(
        "SELECT on_hand FROM commerce_inventory WHERE variant_id = $1 FOR UPDATE",
    )
    .bind(variant)
    .fetch_optional(&mut *conn)
    .await?;
    let res = sqlx::query(
        "INSERT INTO commerce_inventory (variant_id, on_hand, policy, low_stock) VALUES ($1, $2, $3, $4)
         ON CONFLICT (variant_id) DO UPDATE SET on_hand = $2, policy = $3, low_stock = $4, updated_at = now()",
    )
    .bind(variant)
    .bind(on_hand)
    .bind(policy)
    .bind(low_stock)
    .execute(&mut *conn)
    .await;
    if let Err(e) = res {
        if pg_constraint(&e).is_some() {
            return Err(ApiError::field(
                "on_hand",
                "That's less than is already reserved for unpaid orders (or below zero).",
            ));
        }
        return Err(e.into());
    }
    sqlx::query(
        "INSERT INTO commerce_inventory_movements (id, variant_id, on_hand_delta, reason, actor)
         VALUES ($1, $2, $3, 'set', $4)",
    )
    .bind(Uuid::now_v7())
    .bind(variant)
    .bind(on_hand - before.unwrap_or(0))
    .bind(actor)
    .execute(&mut *conn)
    .await?;
    Ok(get(conn, &[variant]).await?.pop())
}
