import { action, type KeyDownEvent } from "@elgato/streamdeck";
import { ApiError, idempotencyKey } from "../api.js";
import { playFace } from "../faces.js";
import { LiveKeyAction, type Face, type KeyTitle } from "./live-key.js";

export type PlaySettings = {
  /** toggle: Play or Stop; play / stop: the key only does that. */
  press?: "toggle" | "play" | "stop";
};

/** Play or stop the selected session. */
@action({ UUID: "com.mrdesjardins.audiorouter.play" })
export class PlayAction extends LiveKeyAction<PlaySettings> {
  protected face(_settings: PlaySettings, actionId: string, title: KeyTitle): Face {
    const playing = this.store.summary?.playing ?? false;
    // State 0 = stopped, 1 = playing: users can pick their own image for each.
    return { svg: playFace({ label: this.label(title, this.store.summary?.name ?? ""), playing, pending: this.pending.has(actionId) }), state: playing ? 1 : 0 };
  }

  override async onKeyDown(ev: KeyDownEvent<PlaySettings>) {
    const sessionId = this.store.summary?.sessionId;
    if (!sessionId || this.store.state !== "online") {
      await ev.action.showAlert();
      return;
    }
    const press = ev.payload.settings.press ?? "toggle";
    // The face can be a poll behind. Let the backend decide using the live runtime.
    const method = press === "stop" ? "session.stop" : press === "play" ? "sessions.play" : "sessions.togglePlay";
    const connection = this.store.connectionGeneration;
    await this.run(ev.action, async () => {
      try {
        await this.store.call(method, { sessionId, idempotencyKey: idempotencyKey(press) });
      } catch (error) {
        // Device consent can be revoked while playing. Stop remains permitted;
        // never retry an ambiguous timeout or turn a denied Start into success.
        if (method !== "sessions.togglePlay" || !(error instanceof ApiError) || error.status !== 403 ||
          connection !== this.store.connectionGeneration) throw error;
        const live = await this.store.call<{ playing: boolean }>("sessions.summary", { sessionId });
        if (!live.playing || connection !== this.store.connectionGeneration) throw error;
        await this.store.call("session.stop", { sessionId, idempotencyKey: idempotencyKey("stop") });
      }
    });
  }
}
