# lunch-money-mcp

Open-source [Model Context Protocol](https://modelcontextprotocol.io) server for the [Lunch Money](https://lunchmoney.app) v2 API. Point Claude, Cursor, Grok, or any other MCP client at it, send a Lunch Money access token, and manage transactions, categories, budgets, accounts, and crypto from the chat.

The server is a small Rust process. Run it with Docker, or deploy the same image on Cloudflare Containers. The crate also builds as a Cloudflare Worker (`--features worker`) for a single-user edge deploy.

Hosted endpoint: `https://lunchmoney.ashaya.xyz/mcp`

## Auth

Lunch Money uses a bearer access token from [the developers page](https://my.lunchmoney.app/developers).

Send it on each request so the server can talk to any account:

- `Authorization: Bearer <token>`
- `X-Lunch-Money-Token: <token>`
- `X-Api-Key: <token>`

For a private single-tenant process, set `LUNCH_MONEY_API_TOKEN` instead and omit the header. On a public server set `REQUIRE_CLIENT_TOKEN=true` so that environment token is not used for anonymous requests. The hosted endpoint requires a client token.

The token is forwarded to `https://api.lunchmoney.dev` and is not stored.

## Run it

```bash
docker build -t lunch-money-mcp .
docker run --rm -p 8080:8080 \
  -e LUNCH_MONEY_API_TOKEN \
  lunch-money-mcp
```

Or from this repo:

```bash
docker compose up --build
```

`GET /health` returns `{"ok":true}`. `POST /mcp` is the MCP endpoint.

## Connect a client

```json
{
  "mcpServers": {
    "lunch-money": {
      "type": "http",
      "url": "https://lunchmoney.ashaya.xyz/mcp",
      "headers": {
        "Authorization": "Bearer YOUR_LUNCH_MONEY_ACCESS_TOKEN"
      }
    }
  }
}
```

Use `http://127.0.0.1:8080/mcp` when you are running the container yourself. With `LUNCH_MONEY_API_TOKEN` set and `REQUIRE_CLIENT_TOKEN` left unset, the header can be omitted.

## What it can do

Amounts follow Lunch Money: **positive is an expense, negative is income**. Dates are `YYYY-MM-DD`. Category id `0` means uncategorized. Do not invent ids; list categories, tags, and accounts first.

| Area | Tools |
| --- | --- |
| Overview | `get_me`, `spending_report`, `get_budget_summary`, `net_worth` |
| Transactions | `list_transactions`, `get_transaction`, `create_transactions`, `update_transaction`, `list_uncategorized`, `list_unreviewed`, `suggest_categories` |
| Mass labeling | `bulk_label_transactions`, `apply_category_rules` |
| Categories, tags, budgets | create, update, and delete, plus `upsert_budget` |
| Accounts | manual accounts, Plaid accounts, `refresh_plaid_accounts` |
| Crypto and history | manual and synced crypto, balance history |
| Recurring | `list_recurring_items`, `get_recurring_item` |
| Anything else in v2 | `lunchmoney_request` |

`bulk_label_transactions` and `apply_category_rules` default to `dry_run: true` and change nothing until you call them again with `dry_run: false`. Deletes require `confirm: true`. Updates are sent to Lunch Money in batches of 500, with a cap of 2000 transactions per call.

`lunchmoney_request` can call any other v2 path (`/me/account/settings`, for example). The host is fixed to the Lunch Money API.

Lunch Money rate limits are about 100 requests per minute per IP. A shared deployment shares that budget. Prefer the bulk tools over one update per transaction. `refresh_plaid_accounts` is limited to about once a minute.

## Develop

```bash
cargo test
cargo run
```

`LUNCH_MONEY_API_BASE_URL` defaults to `https://api.lunchmoney.dev/v2`. The mock server is `https://mock.lunchmoney.dev/v2`.

Build the Worker target (single-user, no container):

```bash
rustup target add wasm32-unknown-unknown
rustup run stable cargo check --target wasm32-unknown-unknown --no-default-features --features worker
```

The container is the right deploy for bulk categorization. A Worker shares the same tool router but has a much smaller subrequest budget.

## Deploy on Cloudflare

The `wrangler.jsonc` in this repo publishes the container and attaches it to a custom hostname. The Cloudflare login needs the `containers:write` scope (`npx wrangler login`). From a machine logged into Wrangler, with Docker running:

```bash
npm install
npx wrangler deploy
printf '%s' "$LUNCH_MONEY_API_TOKEN" | npx wrangler secret put LUNCH_MONEY_API_TOKEN
```

`wrangler.worker.jsonc` deploys the same server as a Worker instead of a container. That fits the Workers runtime, and bulk updates are still batched, but a container is the better place for large labeling jobs.

```bash
npx wrangler deploy -c wrangler.worker.jsonc
```

The hosted server sets `REQUIRE_CLIENT_TOKEN=true`, so the secret is not applied to anonymous requests. Set that variable to `false` only on a private hostname if you want the process token to be the default account.

## License

MIT. Lunch Money's API is their service; this project is an independent client.
