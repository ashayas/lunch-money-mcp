import { DurableObject } from "cloudflare:workers";

const PORT = 8080;
const INACTIVITY_TIMEOUT_MS = 10 * 60 * 1000;

export interface Env {
  LUNCH_MONEY: DurableObjectNamespace<LunchMoneyContainer>;
  REQUIRE_CLIENT_TOKEN?: string;
  LUNCH_MONEY_API_TOKEN?: string;
}

export class LunchMoneyContainer extends DurableObject<Env> {
  private starting: Promise<void> | undefined;
  private monitoring: Promise<void> | undefined;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const container = ctx.container;
    if (container?.running) {
      void ctx.blockConcurrencyWhile(() =>
        container.setInactivityTimeout(INACTIVITY_TIMEOUT_MS),
      );
      this.observeExit();
    }
  }

  async fetch(request: Request): Promise<Response> {
    this.starting ??= this.startAndWaitForPort().finally(() => {
      this.starting = undefined;
    });
    await this.starting;

    const url = new URL(request.url);
    url.protocol = "http:";
    url.host = "container";
    const headers = new Headers(request.headers);
    headers.delete("host");
    const init: RequestInit = {
      method: request.method,
      headers,
      redirect: "manual",
    };
    if (request.method !== "GET" && request.method !== "HEAD") {
      init.body = request.body;
    }
    return this.ctx.container!.getTcpPort(PORT).fetch(new Request(url, init));
  }

  private async startAndWaitForPort(): Promise<void> {
    const container = this.ctx.container;
    if (!container) {
      throw new Error("Container binding is not configured");
    }
    if (!container.running) {
      const requireClient = this.env.REQUIRE_CLIENT_TOKEN ?? "true";
      const env: Record<string, string> = {
        PORT: String(PORT),
        REQUIRE_CLIENT_TOKEN: requireClient,
      };
      if (requireClient !== "true" && this.env.LUNCH_MONEY_API_TOKEN) {
        env.LUNCH_MONEY_API_TOKEN = this.env.LUNCH_MONEY_API_TOKEN;
      }
      container.start({
        image: container.images.base,
        instance: "basic",
        enableInternet: true,
        env,
      });
    }
    this.observeExit();
    await container.setInactivityTimeout(INACTIVITY_TIMEOUT_MS);

    const port = container.getTcpPort(PORT);
    for (let attempt = 0; attempt < 90; attempt++) {
      try {
        const response = await port.fetch("http://container/health", {
          signal: AbortSignal.timeout(1000),
        });
        await response.body?.cancel();
        if (response.ok) return;
      } catch {
        // The process is still starting.
      }
      await scheduler.wait(250);
    }
    throw new Error("Lunch Money MCP container did not become ready");
  }

  private observeExit(): void {
    if (this.monitoring || !this.ctx.container) return;
    this.monitoring = this.ctx.container
      .monitor()
      .catch((error: unknown) => console.error("container exited", error))
      .finally(() => {
        this.monitoring = undefined;
      });
    this.ctx.waitUntil(this.monitoring);
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const stub = env.LUNCH_MONEY.getByName("lunch-money-mcp");
    return stub.fetch(request);
  },
} satisfies ExportedHandler<Env>;
