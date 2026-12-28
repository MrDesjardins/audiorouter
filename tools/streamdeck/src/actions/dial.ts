import { action, SingletonAction, type DialAction, type DialRotateEvent, type DidReceiveSettingsEvent, type WillAppearEvent, type WillDisappearEvent } from "@elgato/streamdeck";
import { idempotencyKey } from "../api.js";
import { dialTarget, type AudioRouterStore } from "../store.js";
import type { StepSettings } from "./step.js";

type Visible = { action: DialAction<StepSettings>; settings: StepSettings; last?: string };
type Saved = { revision: number; nodes: { id: string; parameters: Record<string, unknown> }[] };

@action({ UUID: "com.mrdesjardins.audiorouter.dial" })
export class ValueDial extends SingletonAction<StepSettings> {
  private readonly visible = new Map<string, Visible>();
  private readonly turns = new Map<string, { delta: number; readyAt: number }>();
  private nextTurnAt = 0;
  private inFlight?: Promise<void>;

  constructor(private readonly store: AudioRouterStore) {
    super();
    store.subscribe(() => { for (const entry of this.visible.values()) this.render(entry); });
  }

  override onWillAppear(ev: WillAppearEvent<StepSettings>) {
    if (!ev.action.isDial()) return;
    const entry = { action: ev.action, settings: ev.payload.settings };
    this.visible.set(ev.action.id, entry);
    this.render(entry);
  }

  override onWillDisappear(ev: WillDisappearEvent<StepSettings>) {
    this.visible.delete(ev.action.id);
  }

  override onDidReceiveSettings(ev: DidReceiveSettingsEvent<StepSettings>) {
    const entry = this.visible.get(ev.action.id);
    if (entry) {
      entry.settings = ev.payload.settings;
      this.render(entry);
    }
  }

  private render(entry: Visible) {
    const { nodeId, parameter } = entry.settings;
    const node = this.store.node(nodeId ?? "");
    const spec = node && parameter && this.store.spec(node, parameter);
    const value = node && parameter && this.store.setting(node, parameter);
    const text = this.store.state !== "online" ? this.store.state :
      spec && typeof value === "number" ? `${value} ${spec.unit ?? ""}`.trim() : "Choose setting";
    const feedback = { title: node?.name ?? "AudioRouter", value: text };
    const key = JSON.stringify(feedback);
    if (entry.last === key) return;
    entry.last = key;
    void entry.action.setFeedback(feedback).catch(() => { entry.last = undefined; });
  }

  override async onDialRotate(ev: DialRotateEvent<StepSettings>) {
    const { settings: { nodeId, parameter, step = 1 }, ticks } = ev.payload;
    const sessionId = this.store.summary?.sessionId;
    const node = this.store.node(nodeId ?? "");
    const spec = node && parameter && this.store.spec(node, parameter);
    if (!ticks) return;
    if (!sessionId || !node || !parameter || !spec || spec.type !== "number" || this.store.state !== "online" ||
      !dialTarget(spec) || !Number.isSafeInteger(ticks) || !Number.isFinite(step) || step < 1e-9) {
      await ev.action.showAlert();
      return;
    }

    // A turn is one saved edit, not one journal entry per encoder event.
    const connection = this.store.connectionGeneration;
    const key = JSON.stringify([connection, sessionId, node.id, parameter]);
    const pending = this.turns.get(key);
    const readyAt = performance.now() + 250;
    if (pending) { pending.delta += ticks * step; pending.readyAt = readyAt; return; }
    const batch = { delta: ticks * step, readyAt };
    this.turns.set(key, batch);
    const active = () => connection === this.store.connectionGeneration && sessionId === this.store.summary?.sessionId;
    try {
      while (batch.delta && active()) {
        const wait = Math.max(batch.readyAt, this.nextTurnAt) - performance.now();
        if (wait > 0) {
          await new Promise(resolve => setTimeout(resolve, Math.ceil(wait)));
          continue;
        }
        // All visible dials share one active session revision. Wait for the
        // preceding write before reading it, then recheck the gesture deadline.
        if (this.inFlight) {
          await this.inFlight;
          continue;
        }
        this.nextTurnAt = performance.now() + 120;
        const delta = batch.delta;
        batch.delta = 0;
        const adjust = async () => {
          const saved = await this.store.call<Saved>("sessions.get", { sessionId });
          if (!active()) return;
          const target = saved.nodes.find(item => item.id === node.id);
          const current = target?.parameters?.[parameter] ?? spec.default;
          if (!target || typeof current !== "number") throw new Error("Setting unavailable");
          const raw = Number((current + delta).toFixed(9));
          const next = Math.min(spec.maximum ?? Infinity, Math.max(spec.minimum ?? -Infinity, raw));
          if (next === current) return;
          if (!Number.isSafeInteger(saved.revision)) throw new Error("Missing revision");
          await this.store.call("nodes.set", {
            sessionId, node: node.id, parameters: { [parameter]: next },
            baseRevision: saved.revision, idempotencyKey: idempotencyKey("dial"),
          });
        };
        const operation = adjust();
        this.inFlight = operation.catch(() => {});
        try { await operation; } finally { this.inFlight = undefined; }
      }
    } catch {
      await ev.action.showAlert().catch(() => {});
    } finally {
      this.turns.delete(key);
      this.store.refreshSoon();
    }
  }
}
