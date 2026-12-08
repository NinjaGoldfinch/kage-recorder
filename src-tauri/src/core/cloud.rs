//! The device account's commands. Thin: the logic is `cloud::account`.
//!
//! None of these returns the token, and none logs its arguments.

use super::Ctx;
use crate::cloud::account::CloudStatus;

pub async fn cloud_status(ctx: &Ctx) -> Result<CloudStatus, String> {
    ctx.cloud.status(&ctx.db).await
}

pub async fn cloud_link_with_token(ctx: &Ctx, token: String) -> Result<CloudStatus, String> {
    ctx.cloud.link_with_token(&ctx.db, &token).await
}

pub async fn cloud_unlink(ctx: &Ctx) -> Result<CloudStatus, String> {
    ctx.cloud.unlink(&ctx.db).await
}
