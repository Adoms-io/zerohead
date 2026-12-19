import { SlashComposer } from "../components/slash/SlashComposer";
import { useSlashActions } from "../components/slash/useSlashActions";
import { InvocationText } from "../components/slash/SlashInvocationChip";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { useQueryClient } from "@tanstack/react-query";
import {
  Archive,
  ArchiveRestore,
  ArrowLeft,
  Building2,
  Check,
  ChevronDown,
  ChevronRight,
  Ellipsis,
  MessagesSquare,
  Plus,
  RotateCcw,
  Search,
  Send,
  Square,
  Trash2,
  Unlink,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { queryKeys, subscribeStandaloneChatDelta } from "../api/events";
import {
  useCancelStandaloneChat,
  useCompanies,
  useCreateStandaloneChat,
  useDeleteStandaloneChat,
  useHarnesses,
  useHarnessModels,
  useOpenRouterModels,
  useSendStandaloneChatMessage,
  useStandaloneChat,
  useStandaloneChatAttachments,
  useStandaloneChats,
  useUpdateStandaloneChat,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasSlashDispatch, hasStandaloneChat } from "../api/serverInfo";
import type {
  AdapterKind,
  CompanyId,
  EffortLevel,
  StandaloneChatGetResult,
  StandaloneChatMessage,
  StandaloneChatSummary,
} from "../api/types";
import { ConfirmSheet } from "../components/ConfirmSheet";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import { AttachmentGallery } from "../components/attachments/AttachmentGallery";
import { Button, InlineAlert } from "../components/ui";
import { agoWords } from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { ADAPTER_LABELS } from "../lib/format";
import { formatMoneyE7 } from "../lib/money";
import { useNow } from "../lib/useNow";

const CHAT_HARNESSES: AdapterKind[] = [
  "claude_code",
  "codex",
  "cursor",
  "opencode",
  "pi",
  "antigravity",
];

// These controls can return a notice without starting a model turn.
function isChatQuery(text: string): boolean {
  return /^\/(skills|help|mode)(?:\s|$)/.test(text) ||
    /^\/(company|harness|adapter|model|m|effort|thinking)$/.test(text);
}

function allowedDuringReply(text: string): boolean {
  return /^\/(stop|cancel|cost|usage)$/.test(text) || /^\/(skills|help)(?:\s|$)/.test(text);
}

function isCoarsePointer(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(pointer: coarse)").matches
    : false;
}

function formatTokens(inp: number | null, out: number | null): string | null {
  const total = (inp ?? 0) + (out ?? 0);
  if (total <= 0) return null;
  if (total >= 1000) {
    return `${(total / 1000).toFixed(1)}k tokens`;
  }
  return `${total} tokens`;
}

function formatAssistantMeta(msg: StandaloneChatMessage): string | null {
  const parts: string[] = [];
  if (msg.adapter) {
    parts.push(ADAPTER_LABELS[msg.adapter] ?? msg.adapter);
  }
  if (msg.model) {
    parts.push(msg.model);
  }
  const tokens = formatTokens(msg.input_tokens, msg.output_tokens);
  if (tokens) parts.push(tokens);
  if (msg.cost_e7 != null && msg.cost_e7 > 0) {
    parts.push(formatMoneyE7(msg.cost_e7));
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}

export function StandaloneChatPage() {
  const { chatId } = useParams<{ chatId?: string }>();
  const navigate = useNavigate();
  const { client, connection } = useApi();
  const queryClient = useQueryClient();
  const now = useNow(true, 30_000);

  const supported = hasStandaloneChat(connection.server);
  const [mobilePane, setMobilePane] = useState<"list" | "chat">(chatId ? "chat" : "list");
  const [showArchived, setShowArchived] = useState(false);
  const [search, setSearch] = useState("");
  const [draft, setDraft] = useState("");
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleInput, setTitleInput] = useState("");
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);
  const [contextNotice, setContextNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [liveActivity, setLiveActivity] = useState<Record<string, string>>({});
  const [loadingOlder, setLoadingOlder] = useState(false);

  // Defaults for a brand-new chat before the first message is sent.
  const [newAdapter, setNewAdapter] = useState<AdapterKind | null>(null);
  const [newModel, setNewModel] = useState<string>("");
  const [newEffort, setNewEffort] = useState<EffortLevel | "">("");
  const [newCompanyId, setNewCompanyId] = useState<CompanyId | null>(null);

  const sendingRef = useRef(false);
  const chatGenRef = useRef(0);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);
  const nearBottomRef = useRef(true);

  const chatsQuery = useStandaloneChats(false, supported);
  const archivedChatsQuery = useStandaloneChats(true, supported && showArchived);
  const activeChatQuery = useStandaloneChat(chatId ?? null, supported && Boolean(chatId));
  const chatAttachmentsQuery = useStandaloneChatAttachments(supported ? (chatId ?? null) : null);
  const chatAttachments = useMemo(
    () => chatAttachmentsQuery.data ?? [],
    [chatAttachmentsQuery.data],
  );
  const companiesQuery = useCompanies();
  const harnessesQuery = useHarnesses();

  const createChat = useCreateStandaloneChat();
  const sendMessage = useSendStandaloneChatMessage();
  const cancelChat = useCancelStandaloneChat();
  const updateChat = useUpdateStandaloneChat();
  const deleteChat = useDeleteStandaloneChat();

  const connectedHarnesses = useMemo(() => {
    const list = harnessesQuery.data ?? [];
    return list.filter(
      (h) => h.state === "connected" && CHAT_HARNESSES.includes(h.harness),
    );
  }, [harnessesQuery.data]);

  const effectiveAdapter: AdapterKind | null =
    activeChatQuery.data?.chat.adapter ??
    newAdapter ??
    connectedHarnesses[0]?.harness ??
    null;

  const harnessModelsQuery = useHarnessModels(
    effectiveAdapter ?? undefined,
    Boolean(effectiveAdapter),
  );
  const openRouterEnabled = effectiveAdapter === "pi" || effectiveAdapter === "opencode";
  const openRouterModelsQuery = useOpenRouterModels(openRouterEnabled);

  const modelOptions = useMemo(() => {
    const catalogs = harnessModelsQuery.data ?? [];
    const catalog = catalogs.find((c) => c.harness === effectiveAdapter);
    const items = [...(catalog?.models ?? [])];
    if (openRouterEnabled) {
      for (const m of openRouterModelsQuery.data?.models ?? []) {
        if (!items.some((x) => x.id === m.id)) {
          items.push(m);
        }
      }
    }
    return items;
  }, [effectiveAdapter, openRouterEnabled, harnessModelsQuery.data, openRouterModelsQuery.data]);

  const activeChat = chatId ? (activeChatQuery.data?.chat ?? null) : null;
  const messages = chatId ? (activeChatQuery.data?.messages ?? []) : [];
  const hasMore = chatId ? Boolean(activeChatQuery.data?.has_more) : false;
  const dispatch = hasSlashDispatch(connection.server);
  const target = chatId ? { chat_id: chatId } : { company_id: newCompanyId ?? undefined };
  const slash = useSlashActions({ surface: "chat", ...target });
  const isRunning = activeChat?.is_running ?? false;

  const isChatLoading = Boolean(chatId) && activeChatQuery.isLoading && !activeChat;
  const isChatNotFound = Boolean(chatId) && activeChatQuery.isError && !activeChat;

  const currentModelId = activeChat ? activeChat.model : (newModel || null);
  const currentEffort = activeChat ? activeChat.effort : (newEffort || null);

  const availableEfforts = useMemo<EffortLevel[]>(() => {
    const selected = modelOptions.find((m) => m.id === currentModelId);
    if (selected?.effort_levels && selected.effort_levels.length > 0) {
      return selected.effort_levels;
    }
    return ["low", "medium", "high"];
  }, [modelOptions, currentModelId]);

  const activeAdapterDisconnected = Boolean(
    activeChat &&
      !harnessesQuery.isLoading &&
      !connectedHarnesses.some((h) => h.harness === activeChat.adapter),
  );

  const chatHarnessDisconnected = useMemo(() => {
    if (harnessesQuery.isLoading) return false;
    if (!activeChat) return connectedHarnesses.length === 0;
    return !connectedHarnesses.some((h) => h.harness === activeChat.adapter);
  }, [harnessesQuery.isLoading, activeChat, connectedHarnesses]);

  // Keep mobile pane synced when navigating directly to `/chat/:chatId`.
  useEffect(() => {
    if (chatId) {
      setMobilePane("chat");
    }
  }, [chatId]);

  // Reset per-chat local UI state and bump async generation when switching chats.
  useEffect(() => {
    chatGenRef.current += 1;
    setDraft("");
    setContextNotice(null);
    setActionError(null);
    setEditingTitle(false);
    setConfirmDeleteOpen(false);
    setLoadingOlder(false);
    nearBottomRef.current = true;
  }, [chatId]);

  // Track live tool/thinking activity labels from streaming delta events.
  useEffect(() => {
    return subscribeStandaloneChatDelta((payload) => {
      if (payload.activity) {
        setLiveActivity((prev) => ({ ...prev, [payload.message_id]: payload.activity! }));
      } else if (payload.delta) {
        setLiveActivity((prev) => {
          if (!(payload.message_id in prev)) return prev;
          const next = { ...prev };
          delete next[payload.message_id];
          return next;
        });
      }
    });
  }, []);

  // Clear live activity labels when a message finishes without a trailing text delta.
  useEffect(() => {
    setLiveActivity((prev) => {
      const keys = Object.keys(prev);
      if (keys.length === 0) return prev;
      let changed = false;
      const next = { ...prev };
      for (const id of keys) {
        const msg = messages.find((m) => m.id === id);
        if (msg && msg.status !== "running") {
          delete next[id];
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [messages]);

  // Auto-scroll to bottom only when the user is near the bottom (avoid fighting manual scroll-up
  // and avoid "smooth" jank on every 60ms streaming delta).
  const lastMsg = messages[messages.length - 1];
  const lastMsgContent = lastMsg?.content ?? "";
  useEffect(() => {
    if (!nearBottomRef.current) return;
    if (endRef.current && typeof endRef.current.scrollIntoView === "function") {
      endRef.current.scrollIntoView({ behavior: "auto", block: "end" });
    }
  }, [messages.length, lastMsgContent]);

  function handleStreamScroll() {
    const el = scrollRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    nearBottomRef.current = distance < 80;
  }

  const activeChats = useMemo(() => {
    const q = search.trim().toLowerCase();
    const list = chatsQuery.data ?? [];
    if (!q) return list;
    return list.filter(
      (c) =>
        c.title.toLowerCase().includes(q) ||
        (c.last_preview?.toLowerCase().includes(q) ?? false) ||
        (c.company_name?.toLowerCase().includes(q) ?? false),
    );
  }, [chatsQuery.data, search]);

  const archivedChats = useMemo(() => {
    const q = search.trim().toLowerCase();
    const list = (archivedChatsQuery.data ?? []).filter((c) => c.archived_at != null);
    if (!q) return list;
    return list.filter(
      (c) =>
        c.title.toLowerCase().includes(q) ||
        (c.last_preview?.toLowerCase().includes(q) ?? false),
    );
  }, [archivedChatsQuery.data, search]);

  if (!supported) {
    return (
      <div className="flex h-full items-center justify-center p-6">
        <div className="max-w-md text-center space-y-2">
          <h1 className="text-lg font-medium text-[var(--text)]">Standalone Chat</h1>
          <p className="text-sm text-[var(--text-muted)]">
            Update this computer to API level 42 or newer to use standalone Chat.
          </p>
        </div>
      </div>
    );
  }

  async function handleSend(overrideContent?: string, retry = false) {
    const text = (overrideContent ?? draft).trim();
    if (!text || sendingRef.current) return;
    if (isChatLoading || isChatNotFound || activeChat?.archived_at != null) return;
    if (isRunning && !(dispatch && allowedDuringReply(text))) return;
    const query = dispatch && isChatQuery(text);
    if (chatHarnessDisconnected && !query) return;
    const gen = chatGenRef.current;
    setActionError(null);
    nearBottomRef.current = true;
    sendingRef.current = true;
    try {
      if (!activeChat && query && /^\/(skills|help)$/.test(text)) {
        setDraft("");
        void navigate("/skills");
        return;
      }
      // Compaction needs the ordered user and assistant pair returned by send.
      const compact = /^\/(compact|compress)(?:\s|$)/.test(text);
      if ((activeChat || query) && !compact && await slash.resolve(text)) {
        if (chatGenRef.current === gen) setDraft("");
        return;
      }
      if (chatGenRef.current !== gen) return;
      if (activeChat) {
        if (!retry) setDraft("");
        await sendMessage.mutateAsync({ chat_id: activeChat.id, content: text });
      } else {
        const adapter = effectiveAdapter;
        if (!adapter) {
          setActionError("Connect an agent tool in Settings → Agent tools first.");
          return;
        }
        if (!retry) setDraft("");
        const res = await createChat.mutateAsync({
          adapter,
          model: newModel.trim() || undefined,
          effort: newEffort || undefined,
          company_id: newCompanyId ?? undefined,
          initial_message: text,
        });
        if (chatGenRef.current === gen) {
          setMobilePane("chat");
          void navigate(`/chat/${res.chat.id}`);
        }
      }
    } catch (err) {
      if (chatGenRef.current === gen) {
        setActionError(formatErrorMessage(err, "Could not send message."));
        if (!retry) setDraft(text);
      }
    } finally {
      sendingRef.current = false;
    }
  }

  async function handleLoadEarlier() {
    if (!activeChat || !hasMore || loadingOlder || messages.length === 0) return;
    const firstId = messages[0]?.id;
    if (!firstId) return;
    const gen = chatGenRef.current;
    setLoadingOlder(true);
    setActionError(null);
    try {
      const older = await client.rpc("standalone_chat.get", {
        chat_id: activeChat.id,
        limit: 100,
        before_message_id: firstId,
      });
      if (chatGenRef.current !== gen) return;
      queryClient.setQueryData<StandaloneChatGetResult>(
        queryKeys.standaloneChat(activeChat.id),
        (prev) => {
          if (!prev) return older;
          const existingIds = new Set(prev.messages.map((m) => m.id));
          const prepended = older.messages.filter((m) => !existingIds.has(m.id));
          return {
            ...prev,
            has_more: older.has_more,
            messages: [...prepended, ...prev.messages],
          };
        },
      );
    } catch (err) {
      if (chatGenRef.current === gen) {
        setActionError(formatErrorMessage(err, "Could not load earlier messages."));
      }
    } finally {
      if (chatGenRef.current === gen) {
        setLoadingOlder(false);
      }
    }
  }

  async function handleStop() {
    if (!activeChat) return;
    setActionError(null);
    try {
      await cancelChat.mutateAsync({ chat_id: activeChat.id });
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not stop the reply."));
    }
  }

  async function handleSaveTitle() {
    setEditingTitle(false);
    if (!activeChat) return;
    const trimmed = titleInput.trim();
    if (!trimmed || trimmed === activeChat.title) return;
    try {
      await updateChat.mutateAsync({ chat_id: activeChat.id, title: trimmed });
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not rename chat."));
    }
  }

  async function handleChangeCompany(nextCompanyId: CompanyId | null) {
    setActionError(null);
    if (!activeChat) {
      setNewCompanyId(nextCompanyId);
      return;
    }
    if (nextCompanyId === activeChat.company_id) return;
    const prevName = activeChat.company_name;
    try {
      const res = await updateChat.mutateAsync({
        chat_id: activeChat.id,
        company_id: nextCompanyId,
      });
      if (nextCompanyId === null && prevName) {
        setContextNotice(
          `Disconnected from ${prevName}. Next message starts a fresh independent session.`,
        );
      } else if (res.chat.company_name) {
        setContextNotice(
          `Connected to ${res.chat.company_name} (read-only context). Next message starts a fresh session.`,
        );
      }
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not update company context."));
    }
  }

  async function handleChangeAdapter(nextAdapter: AdapterKind) {
    setActionError(null);
    if (!activeChat) {
      setNewAdapter(nextAdapter);
      setNewModel("");
      setNewEffort("");
      return;
    }
    if (nextAdapter === activeChat.adapter) return;
    try {
      await updateChat.mutateAsync({
        chat_id: activeChat.id,
        adapter: nextAdapter,
        model: null,
        effort: null,
      });
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not change tool."));
    }
  }

  async function handleChangeModel(nextModel: string) {
    setActionError(null);
    const value = nextModel.trim() || null;
    const nextOption = value ? modelOptions.find((m) => m.id === value) : undefined;
    const nextSupportedEfforts =
      nextOption?.effort_levels && nextOption.effort_levels.length > 0
        ? nextOption.effort_levels
        : ["low", "medium", "high"];
    const clearEffort = Boolean(currentEffort && !nextSupportedEfforts.includes(currentEffort));

    if (!activeChat) {
      setNewModel(value ?? "");
      if (clearEffort) setNewEffort("");
      return;
    }
    if (value === activeChat.model) return;
    try {
      await updateChat.mutateAsync({
        chat_id: activeChat.id,
        model: value,
        ...(clearEffort ? { effort: null } : {}),
      });
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not change model."));
    }
  }

  async function handleChangeEffort(nextEffort: string) {
    setActionError(null);
    const value = (nextEffort || null) as EffortLevel | null;
    if (!activeChat) {
      setNewEffort(value ?? "");
      return;
    }
    if (value === activeChat.effort) return;
    try {
      await updateChat.mutateAsync({
        chat_id: activeChat.id,
        effort: value,
      });
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not change effort."));
    }
  }

  async function handleToggleArchive() {
    if (!activeChat) return;
    setActionError(null);
    try {
      const nextArchived = activeChat.archived_at == null;
      await updateChat.mutateAsync({ chat_id: activeChat.id, archived: nextArchived });
      if (nextArchived) {
        setMobilePane("list");
        void navigate("/chat");
      }
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not update archive status."));
    }
  }

  async function handleDelete() {
    if (!activeChat) return;
    setActionError(null);
    try {
      await deleteChat.mutateAsync({ chat_id: activeChat.id });
      setConfirmDeleteOpen(false);
      setMobilePane("list");
      void navigate("/chat");
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not delete chat."));
    }
  }

  function handleComposerKeyDown(e: React.KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key !== "Enter") return;
    if (e.shiftKey || e.nativeEvent.isComposing || e.keyCode === 229 || isCoarsePointer()) {
      return;
    }
    e.preventDefault();
    void handleSend();
  }

  const selectedCompanyId = activeChat ? activeChat.company_id : newCompanyId;
  const companies = companiesQuery.data ?? [];
  const selectedCompanyName = activeChat
    ? activeChat.company_name
    : (companies.find((c) => c.id === newCompanyId)?.name ?? null);

  const showModelControls =
    !isChatLoading && !isChatNotFound && Boolean(effectiveAdapter) && (connectedHarnesses.length > 0 || Boolean(activeChat));
  const modelInCatalog = !currentModelId || modelOptions.some((m) => m.id === currentModelId);
  const effortInCatalog = !currentEffort || availableEfforts.includes(currentEffort);

  return (
    <div className="flex h-full min-h-0 bg-[var(--page)] text-[var(--text)]">
      {/* Left rail: chat list */}
      <aside
        aria-label="Chats"
        className={`${
          mobilePane === "chat" ? "hidden md:flex" : "flex"
        } w-full md:w-[260px] shrink-0 flex-col border-r border-[var(--line)] bg-[var(--side)] min-h-0`}
      >
        <div className="flex items-center justify-between gap-2 border-b border-[var(--line)] px-3 py-3">
          <h1 className="text-sm font-semibold text-[var(--text)]">Chat</h1>
          <Button
            size="sm"
            variant="ghost"
            className="min-h-11 md:min-h-8"
            onClick={() => {
              setContextNotice(null);
              setActionError(null);
              setMobilePane("chat");
              void navigate("/chat");
            }}
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            New chat
          </Button>
        </div>

        <div className="border-b border-[var(--line)] px-3 py-2">
          <div className="relative">
            <Search
              className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]"
              aria-hidden="true"
            />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search chats…"
              aria-label="Search chats"
              className="w-full min-h-11 md:min-h-8 rounded-[var(--rounded-control)] border border-[var(--line)] bg-[var(--page)] py-1.5 pl-8 pr-2.5 text-base sm:text-sm text-[var(--text)] placeholder:text-[var(--text-muted)] focus:border-[var(--field-line)] focus:outline-none"
            />
          </div>
        </div>

        <div className="flex-1 overflow-y-auto px-2 py-2 space-y-1">
          {activeChats.length === 0 ? (
            <p className="px-2 py-6 text-center text-xs text-[var(--text-muted)]">
              {search ? "No matching chats." : "No chats yet. Tap New chat to start."}
            </p>
          ) : (
            activeChats.map((item) => (
              <ChatListItem
                key={item.id}
                chat={item}
                selected={item.id === chatId}
                now={now}
                onSelect={() => setMobilePane("chat")}
              />
            ))
          )}

          <div className="pt-2 border-t border-[var(--line)] mt-2">
            <button
              type="button"
              onClick={() => setShowArchived((v) => !v)}
              className="flex min-h-11 md:min-h-8 w-full items-center gap-1.5 rounded-[var(--rounded-control)] px-2 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--hover)] hover:text-[var(--text)] cursor-pointer"
            >
              {showArchived ? (
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              Archived
            </button>
            {showArchived ? (
              <div className="mt-1 space-y-1">
                {archivedChats.length === 0 ? (
                  <p className="px-2 py-2 text-xs text-[var(--text-muted)]">No archived chats.</p>
                ) : (
                  archivedChats.map((item) => (
                    <ChatListItem
                      key={item.id}
                      chat={item}
                      selected={item.id === chatId}
                      now={now}
                      onSelect={() => setMobilePane("chat")}
                    />
                  ))
                )}
              </div>
            ) : null}
          </div>
        </div>
      </aside>

      {/* Main conversation pane */}
      <section
        aria-label="Conversation"
        className={`${
          mobilePane === "chat" ? "flex" : "hidden md:flex"
        } flex-1 flex-col min-w-0 min-h-0 bg-[var(--page)]`}
      >
        {/* Header bar */}
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--line)] px-4 py-2.5">
          <div className="flex items-center gap-2 min-w-0">
            <button
              type="button"
              aria-label="Back to chats"
              onClick={() => {
                setMobilePane("list");
                if (chatId) void navigate("/chat");
              }}
              className="md:hidden flex h-11 w-11 items-center justify-center rounded-[var(--rounded-control)] text-[var(--text-secondary)] hover:bg-[var(--hover)] cursor-pointer"
            >
              <ArrowLeft className="h-4 w-4" aria-hidden="true" />
            </button>

            {isChatLoading ? (
              <span className="text-sm font-medium text-[var(--text-muted)]">Loading chat…</span>
            ) : isChatNotFound ? (
              <span className="text-sm font-medium text-[var(--text-muted)]">Chat not found</span>
            ) : activeChat ? (
              editingTitle ? (
                <input
                  type="text"
                  autoFocus
                  value={titleInput}
                  onChange={(e) => setTitleInput(e.target.value)}
                  onBlur={() => void handleSaveTitle()}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void handleSaveTitle();
                    if (e.key === "Escape") setEditingTitle(false);
                  }}
                  aria-label="Edit chat title"
                  className="min-h-11 md:min-h-8 rounded-[var(--rounded-control)] border border-[var(--field-line)] bg-[var(--raised)] px-2 py-1 text-base sm:text-sm font-medium text-[var(--text)] focus:outline-none"
                />
              ) : (
                <button
                  type="button"
                  onClick={() => {
                    setTitleInput(activeChat.title);
                    setEditingTitle(true);
                  }}
                  title="Click to rename"
                  className="min-h-11 md:min-h-8 truncate text-left text-sm font-medium text-[var(--text)] hover:underline cursor-pointer"
                >
                  {activeChat.title}
                </button>
              )
            ) : (
              <span className="text-sm font-medium text-[var(--text)]">New chat</span>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {/* Harness / Model / Effort selectors */}
            {showModelControls && effectiveAdapter ? (
              <div className="flex flex-wrap items-center gap-1.5">
                <select
                  aria-label="Agent tool"
                  disabled={isRunning}
                  value={effectiveAdapter}
                  onChange={(e) => void handleChangeAdapter(e.target.value as AdapterKind)}
                  className="min-h-11 md:min-h-8 rounded-[var(--rounded-control)] border border-[var(--line)] bg-[var(--raised)] px-2 py-1 text-base sm:text-sm text-[var(--text)] disabled:opacity-50"
                >
                  {activeAdapterDisconnected && activeChat ? (
                    <option value={activeChat.adapter} disabled>
                      {(ADAPTER_LABELS[activeChat.adapter] ?? activeChat.adapter)} (disconnected)
                    </option>
                  ) : null}
                  {connectedHarnesses.map((h) => (
                    <option key={h.harness} value={h.harness}>
                      {ADAPTER_LABELS[h.harness] ?? h.harness}
                    </option>
                  ))}
                </select>

                <select
                  aria-label="Model"
                  disabled={isRunning}
                  value={currentModelId ?? ""}
                  onChange={(e) => void handleChangeModel(e.target.value)}
                  className="min-h-11 md:min-h-8 max-w-[180px] rounded-[var(--rounded-control)] border border-[var(--line)] bg-[var(--raised)] px-2 py-1 text-base sm:text-sm text-[var(--text)] disabled:opacity-50"
                >
                  <option value="">Default model</option>
                  {!modelInCatalog && currentModelId ? (
                    <option value={currentModelId} disabled>
                      {currentModelId} (saved)
                    </option>
                  ) : null}
                  {modelOptions.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.label || m.id}
                    </option>
                  ))}
                </select>

                <select
                  aria-label="Effort"
                  disabled={isRunning}
                  value={currentEffort ?? ""}
                  onChange={(e) => void handleChangeEffort(e.target.value)}
                  className="min-h-11 md:min-h-8 rounded-[var(--rounded-control)] border border-[var(--line)] bg-[var(--raised)] px-2 py-1 text-base sm:text-sm text-[var(--text)] disabled:opacity-50"
                >
                  <option value="">Default effort</option>
                  {!effortInCatalog && currentEffort ? (
                    <option value={currentEffort} disabled>
                      {currentEffort} (saved)
                    </option>
                  ) : null}
                  {availableEfforts.map((lvl) => (
                    <option key={lvl} value={lvl}>
                      {lvl}
                    </option>
                  ))}
                </select>
              </div>
            ) : null}

            {/* Independent / Company context pill */}
            {!isChatLoading && !isChatNotFound ? (
              <DropdownMenu.Root modal={false}>
                <DropdownMenu.Trigger asChild>
                  <button
                    type="button"
                    disabled={isRunning}
                    title={
                      isRunning
                        ? "Stop the reply before changing company context."
                        : "Choose whether this chat is independent or connected to a company"
                    }
                    data-testid="company-context-pill"
                    className="inline-flex min-h-11 md:min-h-8 items-center gap-1.5 rounded-[var(--rounded-control)] border border-[var(--line)] bg-[var(--raised)] px-2.5 py-1 text-xs text-[var(--text-secondary)] hover:bg-[var(--hover)] hover:text-[var(--text)] disabled:opacity-50 cursor-pointer"
                  >
                    {selectedCompanyName ? (
                      <>
                        <Building2 className="h-3.5 w-3.5 text-[var(--water)]" aria-hidden="true" />
                        <span className="max-w-[140px] truncate">{selectedCompanyName}</span>
                      </>
                    ) : (
                      <>
                        <Unlink className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
                        <span>Independent</span>
                      </>
                    )}
                    <ChevronDown className="h-3 w-3 text-[var(--text-muted)]" aria-hidden="true" />
                  </button>
                </DropdownMenu.Trigger>
                <DropdownMenu.Portal>
                  <DropdownMenu.Content
                    className="menu"
                    align="end"
                    sideOffset={6}
                    collisionPadding={8}
                  >
                    <DropdownMenu.Item
                      className="menu-item"
                      onSelect={() => void handleChangeCompany(null)}
                    >
                      <span className="flex w-4 items-center justify-center">
                        {selectedCompanyId === null ? <Check className="h-3.5 w-3.5" /> : null}
                      </span>
                      <span>
                        {selectedCompanyId !== null
                          ? "Disconnect (Independent)"
                          : "Independent (no company)"}
                      </span>
                    </DropdownMenu.Item>
                    {companies.length > 0 ? <DropdownMenu.Separator className="menu-sep" /> : null}
                    {companies.map((c) => (
                      <DropdownMenu.Item
                        key={c.id}
                        className="menu-item"
                        onSelect={() => void handleChangeCompany(c.id)}
                      >
                        <span className="flex w-4 items-center justify-center">
                          {selectedCompanyId === c.id ? <Check className="h-3.5 w-3.5" /> : null}
                        </span>
                        <span className="truncate">{c.name}</span>
                      </DropdownMenu.Item>
                    ))}
                  </DropdownMenu.Content>
                </DropdownMenu.Portal>
              </DropdownMenu.Root>
            ) : null}

            {/* Overflow menu for existing chat */}
            {activeChat ? (
              <DropdownMenu.Root modal={false}>
                <DropdownMenu.Trigger asChild>
                  <button
                    type="button"
                    aria-label="Chat options"
                    className="flex h-11 w-11 md:h-8 md:w-8 items-center justify-center rounded-[var(--rounded-control)] text-[var(--text-secondary)] hover:bg-[var(--hover)] cursor-pointer"
                  >
                    <Ellipsis className="h-4 w-4" aria-hidden="true" />
                  </button>
                </DropdownMenu.Trigger>
                <DropdownMenu.Portal>
                  <DropdownMenu.Content className="menu" align="end" sideOffset={6}>
                    <DropdownMenu.Item
                      className="menu-item"
                      onSelect={() => void handleToggleArchive()}
                    >
                      {activeChat.archived_at == null ? (
                        <>
                          <Archive className="icon" aria-hidden="true" />
                          Archive chat
                        </>
                      ) : (
                        <>
                          <ArchiveRestore className="icon" aria-hidden="true" />
                          Unarchive chat
                        </>
                      )}
                    </DropdownMenu.Item>
                    <DropdownMenu.Item
                      className="menu-item"
                      onSelect={() => setConfirmDeleteOpen(true)}
                    >
                      <Trash2 className="icon" aria-hidden="true" />
                      Delete chat
                    </DropdownMenu.Item>
                  </DropdownMenu.Content>
                </DropdownMenu.Portal>
              </DropdownMenu.Root>
            ) : null}
          </div>
        </header>

        {/* Message stream */}
        <div
          ref={scrollRef}
          onScroll={handleStreamScroll}
          className="flex-1 overflow-y-auto px-4 py-6"
        >
          <div className="mx-auto w-full max-w-[var(--column-width)] space-y-5">
            {isChatLoading ? (
              <div className="py-16 text-center text-sm text-[var(--text-muted)]" role="status">
                Loading chat…
              </div>
            ) : isChatNotFound ? (
              <div className="py-16 text-center space-y-3">
                <h2 className="text-base font-medium text-[var(--text)]">Chat not found</h2>
                <p className="mx-auto max-w-md text-sm text-[var(--text-muted)]">
                  This chat may have been deleted or is no longer available.
                </p>
                <Button
                  variant="primary"
                  onClick={() => {
                    setMobilePane("chat");
                    void navigate("/chat");
                  }}
                >
                  Start a new chat
                </Button>
              </div>
            ) : (
              <>
                {chatHarnessDisconnected ? (
                  <InlineAlert tone="warning">
                    {connectedHarnesses.length === 0
                      ? "No agent tool is connected yet. "
                      : `${ADAPTER_LABELS[activeChat!.adapter]} is disconnected. `}
                    <Link to="/settings/agent-tools" className="underline">
                      Open Settings → Agent tools
                    </Link>
                  </InlineAlert>
                ) : null}

                {actionError ? <InlineAlert tone="error">{actionError}</InlineAlert> : null}

                {hasMore ? (
                  <div className="flex justify-center">
                    <Button
                      size="sm"
                      variant="ghost"
                      className="min-h-11 md:min-h-8"
                      disabled={loadingOlder}
                      onClick={() => void handleLoadEarlier()}
                    >
                      {loadingOlder ? "Loading…" : "Load earlier messages"}
                    </Button>
                  </div>
                ) : null}

                {!activeChat && messages.length === 0 ? (
                  <div className="py-16 text-center space-y-2">
                    <MessagesSquare
                      className="mx-auto h-7 w-7 text-[var(--text-muted)]"
                      aria-hidden="true"
                    />
                    <h2 className="text-base font-medium text-[var(--text)]">
                      Start an independent chat
                    </h2>
                    <p className="mx-auto max-w-md text-sm text-[var(--text-muted)]">
                      Talk directly with your connected AI tool without creating a company or mixing
                      in company memory. Attach a company above any time for read-only context.
                    </p>
                  </div>
                ) : null}

                {messages.map((msg, idx) => {
                  const previousCommand = messages[idx - 1]?.invocation?.command;
                  const compacting = msg.status === "running" && (previousCommand === "/compact" || previousCommand === "/compress");
                  if (msg.message_kind === "command_notice" || compacting) {
                    return <div key={msg.id} className="slash-notice" role="status">
                      {msg.status === "running" ? "Compacting earlier messages…" : msg.error || msg.content}
                    </div>;
                  }
                  if (msg.role === "user") {
                    return (
                      <div key={msg.id} className="flex justify-end">
                        <div className="chat-owner max-w-[85%] rounded-[var(--rounded-card)] border border-[var(--line)] bg-[var(--raised)] px-3.5 py-2.5 text-sm text-[var(--text)] whitespace-pre-wrap [overflow-wrap:anywhere]">
                          <InvocationText invocation={msg.invocation} text={msg.content} />
                          <div className="mt-1 text-right text-[11px] text-[var(--text-muted)]">
                            {agoWords(msg.created_at, now)}
                          </div>
                        </div>
                      </div>
                    );
                  }

                  const meta = msg.status === "complete" ? formatAssistantMeta(msg) : null;
                  const prevUser =
                    idx > 0 && messages[idx - 1]?.role === "user" ? messages[idx - 1] : null;
                  const activity = liveActivity[msg.id];
                  const msgAttachments = activeChat
                    ? chatAttachments.filter((a) => a.message_id === msg.id)
                    : [];

                  return (
                    <div key={msg.id} className="space-y-1.5">
                      {(msg.content || (msg.status !== "running" && msgAttachments.length === 0)) && (
                        <div className="text-sm leading-relaxed text-[var(--text)]">
                          {msg.content ? (
                            <SafeMarkdown content={msg.content} />
                          ) : (
                            <p className="text-xs text-[var(--text-muted)] italic">No reply text.</p>
                          )}
                        </div>
                      )}
                      {activeChat && msgAttachments.length > 0 ? (
                        <AttachmentGallery
                          attachments={msgAttachments}
                          scope={{ chatId: activeChat.id }}
                        />
                      ) : null}

                      {msg.status === "running" ? (
                        <div
                          className="flex items-center gap-2 text-xs text-[var(--water)]"
                          data-testid="streaming-indicator"
                        >
                          <span
                            className="h-2 w-2 rounded-full bg-[var(--water)] animate-pulse"
                            aria-hidden="true"
                          />
                          <span>{activity || "Thinking…"}</span>
                        </div>
                      ) : null}

                      {meta ? (
                        <p className="text-[11px] text-[var(--text-muted)]">{meta}</p>
                      ) : null}

                      {msg.status === "failed" || msg.status === "cancelled" ? (
                        <div className="flex flex-wrap items-center gap-2 text-xs text-[var(--text-muted)]">
                          <span>
                            {msg.error ||
                              (msg.status === "cancelled" ? "Stopped." : "Reply failed.")}
                          </span>
                          {prevUser && !isRunning ? (
                            <Button
                              size="sm"
                              variant="ghost"
                              onClick={() => void handleSend(prevUser.content, true)}
                            >
                              <RotateCcw className="h-3 w-3" aria-hidden="true" />
                              Retry
                            </Button>
                          ) : null}
                        </div>
                      ) : null}
                    </div>
                  );
                })}

                {contextNotice ? (
                  <p
                    role="status"
                    data-testid="context-notice"
                    className="border-t border-b border-[var(--line)] py-2 text-center text-xs text-[var(--text-muted)]"
                  >
                    {contextNotice}
                  </p>
                ) : null}

                <div ref={endRef} />
              </>
            )}
          </div>
        </div>

        {/* Docked composer */}
        {!isChatLoading && !isChatNotFound ? (
          <div className="border-t border-[var(--line)] bg-[var(--page)] px-4 py-3">
            {slash.feedback}
            <div className="mx-auto flex w-full max-w-[var(--column-width)] items-end gap-2">
              <SlashComposer
                context={{ surface: "chat", ...target, adapter: effectiveAdapter ?? undefined }}
                model={currentModelId}
                value={draft}
                onValueChange={setDraft}
                onRun={text => void handleSend(text)}
                onKeyDown={handleComposerKeyDown}
                disabled={(chatHarnessDisconnected && !dispatch) || activeChat?.archived_at != null}
                placeholder={
                  activeChat?.archived_at != null
                    ? "Unarchive this chat to send messages."
                    : "Message… (Enter to send, Shift+Enter for new line)"
                }
                aria-label="Chat message"
                rows={2}
                className="flex-1 resize-none rounded-input border border-[var(--field-line)] bg-[var(--raised)] p-2 text-base placeholder:text-[var(--text-muted)] disabled:opacity-60 sm:text-sm"
              />
              {isRunning && !(dispatch && allowedDuringReply(draft.trim())) ? (
                <Button
                  variant="secondary"
                  className="min-h-11 md:min-h-9"
                  onClick={() => void handleStop()}
                  disabled={cancelChat.isPending}
                >
                  <Square className="h-3.5 w-3.5" aria-hidden="true" />
                  Stop
                </Button>
              ) : (
                <Button
                  variant="primary"
                  className="min-h-11 md:min-h-9"
                  onClick={() => void handleSend()}
                  disabled={
                    !draft.trim() ||
                    (chatHarnessDisconnected && !(dispatch && isChatQuery(draft.trim()))) ||
                    activeChat?.archived_at != null ||
                    createChat.isPending ||
                    sendMessage.isPending
                  }
                >
                  <Send className="h-3.5 w-3.5" aria-hidden="true" />
                  Send
                </Button>
              )}
            </div>
          </div>
        ) : null}
      </section>

      <ConfirmSheet
        open={confirmDeleteOpen}
        onClose={() => setConfirmDeleteOpen(false)}
        title="Delete this chat?"
        body="This permanently removes the chat history and its workspace folder."
        action="Delete chat"
        onConfirm={handleDelete}
      />
    </div>
  );
}

function ChatListItem({
  chat,
  selected,
  now,
  onSelect,
}: {
  chat: StandaloneChatSummary;
  selected: boolean;
  now: number;
  onSelect: () => void;
}) {
  return (
    <Link
      to={`/chat/${chat.id}`}
      onClick={onSelect}
      className={`block min-h-11 rounded-[var(--rounded-control)] px-2.5 py-2 transition-colors ${
        selected
          ? "bg-[var(--current)] text-[var(--text)]"
          : "text-[var(--text-secondary)] hover:bg-[var(--hover)] hover:text-[var(--text)]"
      }`}
    >
      <div className="flex items-center justify-between gap-1.5">
        <span className="truncate text-xs font-medium text-[var(--text)]">{chat.title}</span>
        <span className="flex shrink-0 items-center gap-1.5 text-[11px] text-[var(--text-muted)]">
          {chat.is_running ? (
            <span
              className="h-1.5 w-1.5 rounded-full bg-[var(--water)] animate-pulse"
              aria-label="Replying"
            />
          ) : null}
          {agoWords(chat.last_message_at, now)}
        </span>
      </div>
      <div className="mt-1 flex items-center justify-between gap-2">
        <span className="truncate text-[11px] text-[var(--text-muted)]">
          {chat.last_preview || "Empty chat"}
        </span>
        <span className="shrink-0 text-[10px] text-[var(--text-muted)]">
          {chat.company_name ?? "Independent"}
        </span>
      </div>
    </Link>
  );
}
