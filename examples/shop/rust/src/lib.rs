//! An implementation of `examples/shop/checkout.assay`: a checkout that reserves stock, takes
//! payment outside the transaction, and leaves an outbox row for the relay to mail.
//!
//! The types and the component shapes come from `assay emit rust --stubs`. The store is the
//! runtime's (`assay_runtime::Db`), and the externals are traits, so the emitted tests can run
//! the shop against recording fakes, under faults, crashes and interleavings.

use assay_runtime::{Db, Dec, Row, StoreError};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum CheckoutError {
    OutOfStock(String),
    PaymentDeclined,
    PaymentUnavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub sku: String,
    pub qty: u32,
    pub price: Dec,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MailError {
    Bounced,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderState {
    Pending,
    Paid,
    Shipped,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PayError {
    Declined,
    Unavailable,
}

#[allow(async_fn_in_trait)]
pub trait Checkout {
    async fn place(&self, customer: &str, lines: &[Line], idem_key: &str) -> Result<String, CheckoutError>;
}

#[allow(async_fn_in_trait)]
pub trait Mailer {
    async fn send(&self, customer: &str, template: &str) -> Result<(), MailError>;
}

#[allow(async_fn_in_trait)]
pub trait Payments {
    async fn charge(&self, amount: &Dec, idem_key: &str) -> Result<String, PayError>;
}

/// A row of `db.orders`.
#[derive(Clone, Debug, PartialEq)]
pub struct OrdersRow {
    pub id: String,
    pub customer: String,
    pub state: OrderState,
    pub total: Dec,
    pub idem_key: String,
}

impl Row for OrdersRow {
    const TABLE: &'static str = "orders";
    fn key(&self) -> String {
        self.id.clone()
    }
    fn unique(&self) -> Vec<(&'static str, String)> {
        vec![("idem_key", format!("{:?}", self.idem_key))]
    }
    fn column(&self, name: &str) -> Option<String> {
        match name {
            "id" => Some(format!("{:?}", self.id)),
            "customer" => Some(format!("{:?}", self.customer)),
            "state" => Some(format!("{:?}", self.state)),
            "total" => Some(format!("{:?}", self.total)),
            "idem_key" => Some(format!("{:?}", self.idem_key)),
            _ => None,
        }
    }
}

/// A row of `db.stock`.
#[derive(Clone, Debug, PartialEq)]
pub struct StockRow {
    pub sku: String,
    pub available: i64,
}

impl Row for StockRow {
    const TABLE: &'static str = "stock";
    fn key(&self) -> String {
        self.sku.clone()
    }
    fn column(&self, name: &str) -> Option<String> {
        match name {
            "sku" => Some(format!("{:?}", self.sku)),
            "available" => Some(format!("{:?}", self.available)),
            _ => None,
        }
    }
}

/// A row of `db.outbox`.
#[derive(Clone, Debug, PartialEq)]
pub struct OutboxRow {
    pub id: String,
    pub order: String,
    pub event: String,
    pub sent: bool,
}

impl Row for OutboxRow {
    const TABLE: &'static str = "outbox";
    fn key(&self) -> String {
        self.id.clone()
    }
    fn column(&self, name: &str) -> Option<String> {
        match name {
            "id" => Some(format!("{:?}", self.id)),
            "order" => Some(format!("{:?}", self.order)),
            "event" => Some(format!("{:?}", self.event)),
            "sent" => Some(format!("{:?}", self.sent)),
            _ => None,
        }
    }
}

/// Transactions that lose a race are retried this many times.
const RETRIES: usize = 8;

/// Mails the outbox: one row per step.
#[derive(Clone, Debug)]
pub struct Relay<TMailer> {
    pub mailer: TMailer,
    pub db: Db,
}

impl<TMailer: Mailer> Relay<TMailer> {
    /// One unit of background work; `false` when there was none.
    pub async fn step(&self) -> bool {
        let mut tx = self.db.begin();
        let Some(next) = tx.all::<OutboxRow>().await.into_iter().find(|o| !o.sent) else { return false };
        let customer = tx.get::<OrdersRow>(&next.order).await.map(|o| o.customer).unwrap_or_default();
        drop(tx);
        if self.mailer.send(&customer, &next.event).await.is_err() {
            // Not sent: the next step tries again.
            return true;
        }
        for _ in 0..RETRIES {
            let mut tx = self.db.begin();
            let Some(mut row) = tx.get::<OutboxRow>(&next.id).await else { break };
            row.sent = true;
            tx.update(row);
            if tx.commit().await.is_ok() {
                break;
            }
        }
        true
    }
}

/// Places orders: reserve, charge, then mark paid (or release).
#[derive(Clone, Debug)]
pub struct Shop<TPayments> {
    pub payments: TPayments,
    pub db: Db,
}

/// What an order takes from each sku.
fn needed(lines: &[Line]) -> BTreeMap<String, i64> {
    let mut by_sku = BTreeMap::new();
    for l in lines {
        *by_sku.entry(l.sku.clone()).or_insert(0) += i64::from(l.qty);
    }
    by_sku
}

fn total(lines: &[Line]) -> Dec {
    lines.iter().map(|l| l.price * Dec::new(i128::from(l.qty), 0)).sum()
}

enum Reserved {
    New(String),
    Earlier(String),
}

impl<TPayments: Payments> Shop<TPayments> {
    /// An order in `Pending` with its stock taken, or the earlier order for this key.
    async fn reserve(&self, customer: &str, lines: &[Line], idem_key: &str) -> Result<Reserved, CheckoutError> {
        let id = format!("order:{idem_key}");
        for _ in 0..RETRIES {
            let mut tx = self.db.begin();
            if let Some(o) = tx.all::<OrdersRow>().await.into_iter().find(|o| o.idem_key == idem_key) {
                return Ok(Reserved::Earlier(o.id));
            }
            for (sku, qty) in needed(lines) {
                let mut s = match tx.get::<StockRow>(&sku).await {
                    Some(s) if s.available >= qty => s,
                    _ => return Err(CheckoutError::OutOfStock(sku)),
                };
                s.available -= qty;
                tx.update(s);
            }
            tx.insert(OrdersRow {
                id: id.clone(),
                customer: customer.to_string(),
                state: OrderState::Pending,
                total: total(lines),
                idem_key: idem_key.to_string(),
            });
            match tx.commit().await {
                Ok(()) => return Ok(Reserved::New(id)),
                // Lost a race (for the stock, or to a place with the same key): read again.
                Err(StoreError::Conflict { .. } | StoreError::Duplicate { .. }) => continue,
            }
        }
        Err(CheckoutError::PaymentUnavailable)
    }

    /// Marks the order paid and leaves its notification in the outbox.
    async fn paid(&self, id: &str) {
        for _ in 0..RETRIES {
            let mut tx = self.db.begin();
            let Some(mut o) = tx.get::<OrdersRow>(id).await else { return };
            o.state = OrderState::Paid;
            tx.update(o);
            tx.insert(OutboxRow { id: format!("{id}:paid"), order: id.to_string(), event: "order_paid".into(), sent: false });
            if tx.commit().await.is_ok() {
                return;
            }
        }
    }

    /// Gives the stock back and removes the order: as if it had never been placed.
    async fn release(&self, id: &str, lines: &[Line]) {
        for _ in 0..RETRIES {
            let mut tx = self.db.begin();
            tx.delete::<OrdersRow>(id);
            for (sku, qty) in needed(lines) {
                if let Some(mut s) = tx.get::<StockRow>(&sku).await {
                    s.available += qty;
                    tx.update(s);
                }
            }
            if tx.commit().await.is_ok() {
                return;
            }
        }
    }
}

impl<TPayments: Payments> Checkout for Shop<TPayments> {
    async fn place(&self, customer: &str, lines: &[Line], idem_key: &str) -> Result<String, CheckoutError> {
        let id = match self.reserve(customer, lines, idem_key).await? {
            Reserved::Earlier(id) => return Ok(id),
            Reserved::New(id) => id,
        };
        // Outside any transaction (rule `no_net_in_tx`).
        match self.payments.charge(&total(lines), idem_key).await {
            Ok(_) => {
                self.paid(&id).await;
                Ok(id)
            }
            Err(e) => {
                self.release(&id, lines).await;
                Err(match e {
                    PayError::Declined => CheckoutError::PaymentDeclined,
                    PayError::Unavailable => CheckoutError::PaymentUnavailable,
                })
            }
        }
    }
}
