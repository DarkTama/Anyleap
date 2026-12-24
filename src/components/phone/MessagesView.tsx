import { useEffect, useMemo, useRef, useState } from "react";
import { Check, Copy, History, Info, Lock, MessageSquare, Send, Users } from "lucide-react";
import {
  phoneGetConversations,
  phoneMarkConversationRead,
} from "@/services/phoneHubService";
import { phoneLinkReply } from "@/lib/tauri";
import { AppAvatar } from "./AppAvatar";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import type { ChatMessage, Conversation } from "@/types/phone";

interface MessagesViewProps {
  serial: string;
  /** Stays the same when the phone's serial changes; `serial` when not given. */
  phoneId?: string;
  /** The Companion feeds this phone: chats outlive adb and may be answered. */
  companion?: boolean;
}

const MAX_REPLY_CHARS = 4096;
/** What the desktop calls the user's own lines. */
const SELF_SENDER = "You";

interface ComposerProps {
  serial: string;
  draftId: string;
  conversation: Conversation;
  companion: boolean;
  onSent: () => Promise<void>;
}

/**
 * The foot of a thread. Keyed by conversation, so a draft never follows the user into another
 * chat, and mounted also while the chat cannot be answered, so that draft is not lost.
 */
function ReplyComposer({ serial, draftId, conversation, companion, onSent }: ComposerProps) {
  // Held outside the component: a dropped link or a new serial remounts it.
  const draft = usePhoneHubStore((s) => s.replyDrafts[draftId] ?? "");
  const setReplyDraft = usePhoneHubStore((s) => s.setReplyDraft);
  const setDraft = (text: string) => setReplyDraft(draftId, text);
  const [sending, setSending] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const inputId = `reply-${conversation.key}`;
  const canReply = Boolean(conversation.canReply);

  async function copyDraft() {
    try {
      await navigator.clipboard.writeText(draft);
      setCopied(true);
    } catch {
      setError("Could not copy the draft");
    }
  }

  async function send() {
    const text = draft.trim();
    if (!text || sending !== null) return;
    setDraft("");
    setError(null);
    setSending(text);
    try {
      await phoneLinkReply(serial, conversation.key, text);
      await onSent();
    } catch (e) {
      setError(String(e));
      const typedSince = usePhoneHubStore.getState().replyDrafts[draftId];
      setDraft(typedSince ? `${text}\n${typedSince}` : text);
    } finally {
      setSending(null);
    }
  }

  return (
    <div className="border-t border-ink-700 bg-ink-900 px-4 py-2.5">
      {sending !== null && (
        <div role="status" className="mb-2 flex flex-col items-end">
          <div className="max-w-[min(520px,85%)] rounded-[12px_4px_12px_12px] border border-gold-400/40 bg-ink-800 px-3 py-2 text-xs leading-[17px] text-text-strong whitespace-pre-wrap break-words opacity-70">
            {sending}
          </div>
          <span className="mt-0.5 font-mono text-[10px] text-text-muted">sending…</span>
        </div>
      )}
      {error && (
        <div
          role="alert"
          className="mb-2 rounded-lg border border-status-danger/40 bg-status-danger-bg px-3 py-2 text-xs text-status-danger"
        >
          {error}
        </div>
      )}
      {canReply ? (
        <>
          <div className="flex items-end gap-2">
            <label htmlFor={inputId} className="sr-only">
              Reply to {conversation.title}
            </label>
            <textarea
              id={inputId}
              rows={2}
              maxLength={MAX_REPLY_CHARS}
              placeholder={`Reply to ${conversation.title}`}
              value={draft}
              onChange={(e) => {
                setDraft(e.target.value);
                setCopied(false);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  void send();
                }
              }}
              className="min-w-0 flex-1 resize-none rounded-lg border border-ink-700 bg-ink-950 px-3 py-2 text-xs text-text-strong placeholder:text-text-muted focus:border-gold-400 focus:outline-none"
            />
            <button
              type="button"
              disabled={!draft.trim() || sending !== null}
              onClick={() => void send()}
              className="btn-tactile inline-flex items-center gap-1.5 rounded-lg bg-gold-400 px-3 py-2 text-xs font-semibold text-ink-950 disabled:opacity-50 cursor-pointer"
            >
              <Send className="h-3.5 w-3.5" />
              Send
            </button>
          </div>
          <div className="mt-1 text-right font-mono text-[10px] text-text-muted">
            {draft.length} / {MAX_REPLY_CHARS}
          </div>
        </>
      ) : (
        <div className="flex flex-wrap items-center gap-2 text-xs text-text-muted">
          {companion ? (
            <>
              <Lock className="h-3.5 w-3.5 shrink-0" />
              <span>This chat cannot be answered from the PC right now.</span>
            </>
          ) : (
            <>
              <Info className="h-3.5 w-3.5 shrink-0" />
              <span>Read-only — replies need the phone.</span>
            </>
          )}
          {draft && (
            <button
              type="button"
              onClick={() => void copyDraft()}
              className="btn-tactile ml-auto inline-flex items-center gap-1 rounded-md border border-ink-700 bg-ink-800 px-2 py-1 text-[11px] text-text hover:border-gold-400 hover:text-text-strong cursor-pointer"
            >
              {copied ? (
                <>
                  <Check className="h-3 w-3 text-status-success" />
                  Draft copied
                </>
              ) : (
                <>
                  <Copy className="h-3 w-3" />
                  Copy draft
                </>
              )}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

const EMPTY_CONVERSATIONS: Conversation[] = [];

const SENDER_COLORS = [
  "text-mist-300",
  "text-gold-400",
  "text-status-success",
  "text-status-warning",
];

function senderColorClass(name: string): string {
  let hash = 0;
  for (let i = 0; i < name.length; i++) {
    hash += name.charCodeAt(i);
  }
  return SENDER_COLORS[hash % SENDER_COLORS.length];
}

function formatMessageTime(ms: number): string {
  if (!ms) return "";
  return new Date(ms).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function MessagesView({
  serial,
  phoneId = serial,
  companion = false,
}: MessagesViewProps) {
  const conversations = usePhoneHubStore(
    (s) => s.conversationsBySerial[serial] ?? EMPTY_CONVERSATIONS,
  );
  const applyConversations = usePhoneHubStore((s) => s.applyConversations);
  const markConversationReadLocal = usePhoneHubStore(
    (s) => s.markConversationReadLocal,
  );

  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [newDividerCount, setNewDividerCount] = useState<number>(0);
  const threadBodyRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setSelectedKey(null);
    setNewDividerCount(0);
    let cancelled = false;
    phoneGetConversations(serial)
      .then((list) => {
        if (!cancelled) applyConversations(serial, list);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [serial, applyConversations]);

  // adb-only phones keep the names their dump gives.
  const isOwn = (m: ChatMessage) =>
    m.sender === SELF_SENDER || (companion && Boolean(m.fromMe));
  const senderName = (m: ChatMessage) => (isOwn(m) ? SELF_SENDER : m.sender);

  // Group conversations by appLabel (preserving newest-first order)
  const appGroups = useMemo(() => {
    const map = new Map<string, { label: string; items: Conversation[] }>();
    for (const c of conversations) {
      const label = c.appLabel || c.package;
      const existing = map.get(c.package);
      if (existing) {
        existing.items.push(c);
      } else {
        map.set(c.package, { label, items: [c] });
      }
    }
    return Array.from(map.entries()).map(([pkg, data]) => ({
      pkg,
      label: data.label,
      items: data.items,
    }));
  }, [conversations]);

  const selectedConversation = useMemo(
    () => conversations.find((c) => c.key === selectedKey) ?? null,
    [conversations, selectedKey],
  );

  // Follow the thread to its newest line.
  const messageCount = selectedConversation?.messages.length ?? 0;
  useEffect(() => {
    const body = threadBodyRef.current;
    if (body) body.scrollTop = body.scrollHeight;
  }, [selectedKey, messageCount]);

  async function refreshConversations() {
    // The sent reply already succeeded; a failed re-read is not a send error.
    await phoneGetConversations(serial)
      .then((list) => applyConversations(serial, list))
      .catch(() => {});
  }

  function handleSelectConversation(c: Conversation) {
    setNewDividerCount(c.unread > 0 ? c.unread : 0);
    setSelectedKey(c.key);
    if (c.unread > 0) {
      markConversationReadLocal(serial, c.key);
      void phoneMarkConversationRead(serial, c.key).catch(() => {});
    }
  }

  if (conversations.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
        <MessageSquare className="mb-2 h-10 w-10 text-ink-700" />
        <h2 className="text-sm font-semibold text-text-strong">No messages yet</h2>
        <p className="mt-1 max-w-md text-xs text-text">
          Messages appear here while your phone is connected; only messages that arrive as notifications are captured.
        </p>
        <p className="mt-1.5 max-w-md text-xs text-text-muted">
          {companion
            ? "Kept in memory until AnyLeap closes or the phone is unpaired."
            : "History is kept in memory only and is cleared when the phone disconnects or AnyLeap closes."}
        </p>
      </div>
    );
  }

  const uniqueSenders = selectedConversation
    ? new Set(selectedConversation.messages.map((m) => m.sender)).size
    : 0;

  return (
    <div className="flex flex-1 min-h-0 overflow-hidden">
      {/* Left: conversation list */}
      <aside
        aria-label="Conversations"
        className="flex w-[260px] shrink-0 flex-col border-r border-ink-700 bg-ink-950 xl:w-[300px]"
      >
        <div className="flex-1 overflow-y-auto p-2 space-y-3">
          {appGroups.map((group) => (
            <section key={group.pkg} aria-label={group.label}>
              <div className="flex items-center gap-1.5 px-2 py-1.5 font-mono text-[10px] font-bold uppercase tracking-wider text-text-muted">
                <AppAvatar
                  label={group.label}
                  packageName={group.pkg}
                  sizeClass="h-4 w-4 text-[9px]"
                />
                <span>{group.label}</span>
                <span className="rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 text-[10px] font-normal text-text">
                  {group.items.length}
                </span>
              </div>
              <div className="space-y-0.5">
                {group.items.map((c) => {
                  const last = c.messages[c.messages.length - 1];
                  const isCurrent = selectedKey === c.key;
                  const isUnread = c.unread > 0;
                  return (
                    <button
                      key={c.key}
                      type="button"
                      aria-current={isCurrent ? "true" : undefined}
                      onClick={() => handleSelectConversation(c)}
                      className={`btn-tactile flex w-full items-center gap-2.5 rounded-[10px] border p-2 text-left cursor-pointer ${
                        isCurrent
                          ? "border-ink-700 bg-ink-900"
                          : "border-transparent hover:bg-ink-900"
                      }`}
                    >
                      <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-ink-700 bg-ink-800 text-[13px] font-bold text-text-strong">
                        {c.isGroup ? (
                          <Users className="h-4 w-4" />
                        ) : (
                          (c.title[0] || "?").toUpperCase()
                        )}
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="flex items-center justify-between gap-2">
                          <span className="truncate text-xs font-semibold text-text-strong">
                            {c.title}
                          </span>
                          <span className="shrink-0 font-mono text-[10px] text-text-muted">
                            {last ? formatMessageTime(last.timestampMs) : ""}
                          </span>
                        </span>
                        <span className="mt-0.5 flex items-center justify-between gap-2">
                          <span
                            className={`truncate text-[11px] ${
                              isUnread ? "text-text" : "text-text-muted"
                            }`}
                          >
                            {last
                              ? `${c.isGroup ? `${senderName(last)}: ` : ""}${last.text}`
                              : ""}
                          </span>
                          {isUnread && (
                            <span
                              aria-label={`${c.unread} unread`}
                              className="inline-flex min-w-[18px] shrink-0 items-center justify-center rounded-full bg-gold-400 px-1.5 py-0.5 font-mono text-[10px] font-bold leading-none text-ink-950"
                            >
                              {c.unread}
                            </span>
                          )}
                        </span>
                      </span>
                    </button>
                  );
                })}
              </div>
            </section>
          ))}
        </div>

        <div className="flex items-start gap-2 border-t border-ink-700 bg-ink-900 px-3 py-2.5 text-[11px] leading-[15px] text-text">
          <Lock className="mt-0.5 h-4 w-4 shrink-0 text-text-muted" />
          {companion ? (
            <span>Kept in memory until AnyLeap closes or the phone is unpaired.</span>
          ) : (
            <span>
              <strong className="font-semibold text-text-strong">
                History is cleared when your phone disconnects.
              </strong>{" "}
              Kept in memory only; never saved to disk.
            </span>
          )}
        </div>
      </aside>

      {/* Right: thread view */}
      <section className="flex min-w-0 flex-1 flex-col bg-ink-950">
        {!selectedConversation ? (
          <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
            <MessageSquare className="mb-2 h-10 w-10 text-ink-700" />
            <h2 className="text-sm font-semibold text-text-strong">
              Select a conversation
            </h2>
            <p className="mt-1 text-xs text-text">
              Messages stay on this PC in memory only.
            </p>
          </div>
        ) : (
          <>
            <div className="flex items-center gap-2.5 border-b border-ink-700 bg-ink-900 px-4 py-2.5">
              <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-ink-700 bg-ink-800 text-[13px] font-bold text-text-strong">
                {selectedConversation.isGroup ? (
                  <Users className="h-4 w-4" />
                ) : (
                  (selectedConversation.title[0] || "?").toUpperCase()
                )}
              </span>
              <div className="min-w-0 flex-1">
                <div className="truncate text-[13px] font-semibold text-text-strong">
                  {selectedConversation.title}
                </div>
                <div className="text-[11px] text-text-muted">
                  {selectedConversation.appLabel || selectedConversation.package}
                  {selectedConversation.isGroup ? ` · ${uniqueSenders} senders` : ""}
                </div>
              </div>
              <span className="inline-flex items-center gap-1 rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 font-mono text-[11px] text-text">
                <History className="h-3 w-3" />
                {selectedConversation.messages.length} message
                {selectedConversation.messages.length === 1 ? "" : "s"} · in memory only
              </span>
            </div>

            <div
              ref={threadBodyRef}
              role="log"
              aria-label={`Messages in ${selectedConversation.title}`}
              tabIndex={0}
              className="flex flex-1 flex-col gap-2.5 overflow-y-auto p-4"
            >
              {selectedConversation.messages.map((m, idx) => {
                const dividerIdx = Math.max(
                  0,
                  selectedConversation.messages.length - newDividerCount,
                );
                const showDivider = newDividerCount > 0 && idx === dividerIdx;
                return (
                  <div key={`${m.timestampMs}-${m.sender}-${idx}`} className="contents">
                    {showDivider && (
                      <div
                        role="separator"
                        className="flex items-center gap-2.5 font-mono text-[11px] font-semibold text-gold-400"
                      >
                        <span className="flex-1 border-t border-gold-600" />
                        <span>
                          {newDividerCount} new message{newDividerCount > 1 ? "s" : ""}
                        </span>
                        <span className="flex-1 border-t border-gold-600" />
                      </div>
                    )}
                    <div
                      className={`max-w-[min(520px,85%)] ${
                        isOwn(m) ? "self-end text-right" : ""
                      }`}
                    >
                      <div
                        className={`mb-0.5 text-[11px] font-semibold ${
                          isOwn(m) ? "text-gold-400" : senderColorClass(m.sender)
                        }`}
                      >
                        {senderName(m)}
                      </div>
                      <div
                        className={`border px-3 py-2 text-left text-xs leading-[17px] text-text-strong whitespace-pre-wrap break-words ${
                          isOwn(m)
                            ? "rounded-[12px_4px_12px_12px] border-gold-400/40 bg-ink-800"
                            : "rounded-[4px_12px_12px_12px] border-ink-700 bg-ink-900"
                        }`}
                      >
                        {m.text}
                      </div>
                      <div className="mt-0.5 font-mono text-[10px] text-text-muted">
                        {formatMessageTime(m.timestampMs)}
                        {m.localEcho &&
                          ` · Passed to ${selectedConversation.appLabel || selectedConversation.package}`}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>

            <ReplyComposer
              key={`${serial}::${selectedConversation.key}`}
              serial={serial}
              draftId={`${phoneId}::${selectedConversation.key}`}
              conversation={selectedConversation}
              companion={companion}
              onSent={refreshConversations}
            />
          </>
        )}
      </section>
    </div>
  );
}
