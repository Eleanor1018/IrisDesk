import { useCallback, useEffect, useRef, useState } from 'react';
import type { ClipboardEvent, FormEvent } from 'react';
import { useDesktopSettings } from './lib/useDesktopSettings';
import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronUp,
  ClipboardPaste,
  Clock,
  Copy,
  Eye,
  EyeOff,
  Globe,
  Info,
  Laptop,
  Monitor,
  Pause,
  Pencil,
  Play,
  Plus,
  Radio,
  RefreshCw,
  Server,
  Settings,
  ShieldCheck,
  Square,
  Trash2,
  Wifi,
  WifiOff,
  X,
} from 'lucide-react';
import {
  INITIAL_IDLE_STATUS,
  PREVIEW_ACTION_MESSAGE,
  approveConnection,
  configureDesk,
  dialPeer,
  dismissResult,
  fetchStatus,
  findSavedPeerById,
  forgetDevice,
  forgetPeer,
  formatBackendError,
  formatShortPeerId,
  isDesktopRuntime,
  isValidDirectoryUrl,
  pinPeer,
  rememberDevice,
  renamePeer,
  rotateDesk,
  setDirectory,
  setHostMedia,
  setPeerAccess,
  setService,
  startSession,
  stopSession,
  validateDirectoryUrl,
} from './api/backend';
import type {
  PeerAccess,
  Phase,
  PresenceState,
  QualityMode,
  SavedDevice,
  SavedPeer,
  Status,
} from './api/backend';
import { AccessConfirmDialog } from './components/AccessConfirmDialog';
import { ApprovalDialog } from './components/ApprovalDialog';
import { SessionTools } from './components/SessionTools';
import { Settings as SettingsFrame, PeerPreferences, QuickWake } from './components/Settings';
import type { SettingsPage } from './components/Settings';
import { loadWake, wakePeer } from './api/tools';
import { WakeButton } from './components/WakeButton';
import { SessionPanel } from './components/SessionPanel';
import { IrisMark, Segmented, Switch } from './components/UiParts';
import {
  classifyConnectInput,
  decideDeskSync,
  formatDeskInvite,
  formatDeskNumber,
  formatDeskNumberDraft,
  formatDeskRemaining,
  formatDeskRemainingAria,
  isLegacyConnectKind,
  parseDeskInvite,
  resolveConnectSubmission,
  resolveRightCardState,
  sanitizeDeskPinDraft,
  shouldShowPinField,
} from './lib/desk';
import type { NetworkMode } from './lib/desk';
import {
  applyTheme,
  copyText,
  formatServerHost,
  hasCredentialPath,
  isPrivateServiceAlias,
  isValidWssUrl,
  loadPreferences,
  maskServerUrl,
  pasteText,
  resolveTheme,
  savePreferences,
} from './lib/storage';
import type { Preferences, ThemeMode } from './lib/storage';

type TabKey = 'connect' | 'devices' | 'settings';

const NETWORK_MODE_STORAGE_KEY = 'irisdesk.networkMode';

function loadNetworkMode(): NetworkMode {
  try {
    return window.localStorage.getItem(NETWORK_MODE_STORAGE_KEY) === 'lan' ? 'lan' : 'public';
  } catch {
    return 'public';
  }
}

function saveNetworkMode(mode: NetworkMode): void {
  try {
    window.localStorage.setItem(NETWORK_MODE_STORAGE_KEY, mode);
  } catch {
    // Ignore storage failures.
  }
}

function formatInviteRemaining(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  const total = Math.ceil(seconds);
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  return `${mins}:${String(secs).padStart(2, '0')}`;
}

function formatEditableDirectoryUrl(value: string): string {
  const trimmed = value.trim();
  if (!trimmed || isPrivateServiceAlias(trimmed) || hasCredentialPath(trimmed)) {
    return '';
  }
  return trimmed;
}

function formatDeviceDisplayName(name: string): string {
  if (isPrivateServiceAlias(name) || name.toLowerCase().includes('.irisdesk.invalid')) {
    return '专属公网服务';
  }
  return name;
}

const COMPACT_PHASE: Record<Phase, string> = {
  idle: '就绪',
  starting: '启动中',
  waiting: '等待连接',
  connecting: '连接中',
  approval: '待确认',
  streaming: '已连接',
  error: '异常',
};

const QUALITY_OPTIONS: readonly { value: QualityMode; label: string }[] = [
  { value: 'text', label: '清晰' },
  { value: 'smooth', label: '流畅' },
];

const THEME_OPTIONS: readonly { value: ThemeMode; label: string }[] = [
  { value: 'system', label: '系统' },
  { value: 'light', label: '浅色' },
  { value: 'dark', label: '深色' },
];

const PRESENCE_LABEL: Record<PresenceState, string> = {
  off: '未启用',
  connecting: '连接中',
  online: '在线',
  offline: '离线',
};

const ACCESS_OPTIONS: readonly { value: PeerAccess; label: string }[] = [
  { value: 'ask', label: '每次确认' },
  { value: 'view', label: '允许观看' },
  { value: 'control', label: '允许控制' },
];

export function App() {
  const desktop = isDesktopRuntime();
  const [tab, setTab] = useState<TabKey>('connect');
  const bodyRef = useRef<HTMLElement>(null);
  const [page, setPage] = useState<SettingsPage>('general');
  const [wakeTarget, setWakeTarget] = useState('');
  const [wakeNotice, setWakeNotice] = useState('');
  useEffect(() => {
    bodyRef.current?.scrollTo(0, 0);
  }, [tab, page]);
  const [prefs, setPrefs] = useState<Preferences>(() => loadPreferences());
  const [status, setStatus] = useState<Status>(INITIAL_IDLE_STATUS);
  const [hasStatus, setHasStatus] = useState(false);
  const [statusStale, setStatusStale] = useState(false);
  const [networkMode, setNetworkMode] = useState<NetworkMode>(() => loadNetworkMode());
  const [explicitServer, setExplicitServer] = useState('');
  const [serviceInput, setServiceInput] = useState('');
  const [directoryInput, setDirectoryInput] = useState('');
  const [directoryDirty, setDirectoryDirty] = useState(false);
  const [pendingConfirm, setPendingConfirm] = useState<{
    key: string;
    expiresAt: number;
  } | null>(null);
  const confirmBannerRef = useRef<HTMLDivElement | null>(null);

  const [viewerInvite, setViewerInvite] = useState('');
  const [viewerInviteShown, setViewerInviteShown] = useState(false);
  const [viewerPin, setViewerPin] = useState('');
  const [viewerPinShown, setViewerPinShown] = useState(false);
  const [selectedPeerId, setSelectedPeerId] = useState('');
  const [startingShare, setStartingShare] = useState(false);
  const [copiedShareInvite, setCopiedShareInvite] = useState('');
  const [deskSyncing, setDeskSyncing] = useState(false);
  const [deskRotating, setDeskRotating] = useState(false);
  const [deskSyncError, setDeskSyncError] = useState('');
  const [deskPinHidden, setDeskPinHidden] = useState(false);
  const [copiedDeskInvite, setCopiedDeskInvite] = useState('');
  const [copiedDeskId, setCopiedDeskId] = useState('');
  const [advancedNetworkOpen, setAdvancedNetworkOpen] = useState(false);
  const [newDeviceName, setNewDeviceName] = useState('');
  const [newDeviceEndpoint, setNewDeviceEndpoint] = useState('');
  const [editingPeer, setEditingPeer] = useState<{ id: string; name: string } | null>(null);
  const [confirmDeleteKey, setConfirmDeleteKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState('');
  const { desktopSettings, changingSetting, changeDesktopSetting } = useDesktopSettings(
    desktop && tab === 'settings',
    status.phase === 'streaming' && status.role === 'host',
    setActionError,
  );
  const [pollError, setPollError] = useState('');
  const [approvalError, setApprovalError] = useState('');
  const [approvalDraft, setApprovalDraft] = useState<{
    id: string;
    control: boolean;
    clipboard: boolean;
  }>({ id: '', control: false, clipboard: false });
  const [pendingAccess, setPendingAccess] = useState<{
    peerId: string;
    peerName: string;
    currentAccess: PeerAccess;
    targetAccess: 'view' | 'control';
  } | null>(null);
  const [accessConfirmError, setAccessConfirmError] = useState('');

  const statusSeqRef = useRef(0);
  const appliedSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const lastSyncedDirectoryRef = useRef('');
  const hostMediaErrorRef = useRef('');
  const lastDeskSyncRef = useRef<boolean | null>(null);
  const deskSyncSeqRef = useRef(0);
  const deskRotateSeqRef = useRef(0);
  const shareCopyTimerRef = useRef<number | null>(null);
  const deskCopyTimerRef = useRef<number | null>(null);
  const deskIdCopyTimerRef = useRef<number | null>(null);
  const inviteInputRef = useRef<HTMLInputElement | null>(null);
  const pinInputRef = useRef<HTMLInputElement | null>(null);
  const serviceInputRef = useRef<HTMLInputElement | null>(null);
  const directoryInputRef = useRef<HTMLInputElement | null>(null);
  const renameInputRef = useRef<HTMLInputElement | null>(null);
  const accessTriggerRef = useRef<HTMLSelectElement | null>(null);

  const updatePrefs = useCallback((patch: Partial<Preferences>) => {
    setPrefs((prev) => {
      const next = { ...prev, ...patch };
      savePreferences(next);
      return next;
    });
  }, []);

  useEffect(() => {
    applyTheme(prefs.theme);
    if (prefs.theme !== 'system' || !window.matchMedia) return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = () => applyTheme('system');
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, [prefs.theme]);

  useEffect(() => {
    if (!desktop) return;
    let active = true;
    const syncHostMedia = async () => {
      try {
        await setHostMedia(prefs.quality, prefs.hardware);
        if (!active || !hostMediaErrorRef.current) return;
        const prevErr = hostMediaErrorRef.current;
        hostMediaErrorRef.current = '';
        setActionError((current) => (current === prevErr ? '' : current));
      } catch (err) {
        if (!active) return;
        const msg = formatBackendError(err);
        hostMediaErrorRef.current = msg;
        setActionError(msg);
      }
    };
    void syncHostMedia();
    return () => {
      active = false;
    };
  }, [desktop, prefs.quality, prefs.hardware]);

  const refreshStatus = useCallback(
    async (silent: boolean): Promise<Status | null> => {
      if (!desktop) return INITIAL_IDLE_STATUS;
      const seq = ++statusSeqRef.current;
      try {
        const next = await fetchStatus();
        if (!mountedRef.current || seq < appliedSeqRef.current) return null;
        appliedSeqRef.current = seq;
        setStatus(next);
        setHasStatus(true);
        setStatusStale(false);
        setPollError('');
        return next;
      } catch (err) {
        if (!mountedRef.current || seq < appliedSeqRef.current) return null;
        setStatusStale(true);
        const msg = formatBackendError(err);
        if (silent) {
          setPollError(msg);
        } else {
          setActionError(msg);
        }
        return null;
      }
    },
    [desktop],
  );

  useEffect(() => {
    mountedRef.current = true;
    if (!desktop) {
      return () => {
        mountedRef.current = false;
      };
    }
    let active = true;
    let timer: number | null = null;
    const tick = async () => {
      if (!active) return;
      await refreshStatus(true);
      if (active) {
        timer = window.setTimeout(() => {
          void tick();
        }, 500);
      }
    };
    void tick();
    return () => {
      active = false;
      mountedRef.current = false;
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [desktop, refreshStatus]);

  useEffect(() => {
    return () => {
      if (shareCopyTimerRef.current !== null) {
        window.clearTimeout(shareCopyTimerRef.current);
      }
      if (deskCopyTimerRef.current !== null) {
        window.clearTimeout(deskCopyTimerRef.current);
      }
      if (deskIdCopyTimerRef.current !== null) {
        window.clearTimeout(deskIdCopyTimerRef.current);
      }
    };
  }, []);

  const syncDeskEnabled = useCallback(
    async (enabled: boolean) => {
      if (!desktop) return;
      const seq = ++deskSyncSeqRef.current;
      setDeskSyncing(true);
      setDeskSyncError('');
      try {
        await configureDesk(enabled);
        if (!mountedRef.current || seq !== deskSyncSeqRef.current) return;
        await refreshStatus(true);
      } catch (err) {
        if (!mountedRef.current || seq !== deskSyncSeqRef.current) return;
        if (enabled) {
          setDeskSyncError(formatBackendError(err));
        }
      } finally {
        if (mountedRef.current && seq === deskSyncSeqRef.current) {
          setDeskSyncing(false);
        }
      }
    },
    [desktop, refreshStatus],
  );

  useEffect(() => {
    const decision = decideDeskSync({
      desktop,
      hasStatus,
      deskAvailable: status.deskAvailable,
      networkMode,
      deskEnabled: prefs.deskEnabled,
      lastSynced: lastDeskSyncRef.current,
    });
    lastDeskSyncRef.current = decision.nextSynced;
    if (!decision.shouldSync) return;
    void syncDeskEnabled(decision.enabled);
  }, [desktop, hasStatus, status.deskAvailable, networkMode, prefs.deskEnabled, syncDeskEnabled]);

  useEffect(() => {
    if (status.deskConnected || !prefs.deskEnabled || networkMode !== 'public') {
      setDeskSyncError('');
    }
  }, [status.deskConnected, prefs.deskEnabled, networkMode]);

  useEffect(() => {
    setEditingPeer(null);
    setConfirmDeleteKey('');
    setPendingAccess(null);
    setAccessConfirmError('');
  }, [tab]);

  useEffect(() => {
    if (!hasStatus) return;
    if (status.directory !== lastSyncedDirectoryRef.current) {
      lastSyncedDirectoryRef.current = status.directory;
      if (!directoryDirty) {
        setDirectoryInput(formatEditableDirectoryUrl(status.directory));
      }
    }
  }, [directoryDirty, hasStatus, status.directory]);

  useEffect(() => {
    if (!pendingAccess) return;
    if (status.phase === 'approval' && status.role === 'host') {
      setPendingAccess(null);
      setAccessConfirmError('');
      return;
    }
    const livePeer = findSavedPeerById(status.peers, pendingAccess.peerId);
    if (!livePeer || livePeer.access === pendingAccess.targetAccess) {
      setPendingAccess(null);
      setAccessConfirmError('');
    }
  }, [pendingAccess, status.peers, status.phase, status.role]);

  useEffect(() => {
    if (editingPeer && !status.peers.some((peer) => peer.id === editingPeer.id)) {
      setEditingPeer(null);
    }
  }, [editingPeer, status.peers]);

  const editingPeerId = editingPeer?.id ?? '';
  useEffect(() => {
    if (editingPeerId) {
      renameInputRef.current?.focus();
      renameInputRef.current?.select();
    }
  }, [editingPeerId]);

  useEffect(() => {
    if (!confirmDeleteKey) return;
    if (confirmDeleteKey.startsWith('peer:')) {
      const peerId = confirmDeleteKey.slice(5);
      if (!status.peers.some((peer) => peer.id === peerId)) {
        setConfirmDeleteKey('');
      }
    } else if (confirmDeleteKey.startsWith('server:')) {
      const serverName = confirmDeleteKey.slice(7);
      if (!status.devices.some((dev) => dev.name === serverName)) {
        setConfirmDeleteKey('');
      }
    }
  }, [confirmDeleteKey, status.devices, status.peers]);

  useEffect(() => {
    if (!confirmDeleteKey) return;
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') setConfirmDeleteKey('');
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [confirmDeleteKey]);

  useEffect(() => {
    setApprovalError('');
    if (status.phase !== 'approval') {
      setApprovalDraft({ id: '', control: false, clipboard: false });
    }
  }, [status.approvalId, status.phase]);

  const activePublicServer = explicitServer.trim() || status.defaultServer.trim();
  const directoryEnabled = hasStatus && Boolean(status.directory);
  const effectiveIdentity = prefs.identity || directoryEnabled;
  useEffect(() => {
    if (status.toolsFocus > 0 && status.phase === 'streaming' && status.toolsAvailable) {
      setPage('session');
      setTab('settings');
    }
  }, [status.toolsFocus, status.phase, status.toolsAvailable]);

  const sessionToolsAvailable =
    status.phase === 'streaming' && !status.reconnecting && status.toolsAvailable;
  useEffect(() => {
    if (page === 'session' && !sessionToolsAvailable) {
      setPage('general');
      setTab('connect');
    }
  }, [page, sessionToolsAvailable]);

  function openSettings(next: SettingsPage) {
    setPage(next);
    setTab('settings');
  }

  const isSessionActive = status.phase !== 'idle' && status.phase !== 'error';
  const hasBoundPeer =
    status.peer.trim().length > 0 ||
    status.peerId.length > 0 ||
    status.checkCode.trim().length > 0;
  const isInlineHostStarting =
    hasStatus &&
    status.role === 'host' &&
    status.phase === 'starting' &&
    !status.reconnecting &&
    !hasBoundPeer;
  const isInlineHostWaiting =
    hasStatus &&
    status.role === 'host' &&
    status.phase === 'waiting' &&
    !status.reconnecting &&
    !hasBoundPeer;
  const isInlineHostActive = isInlineHostStarting || isInlineHostWaiting || startingShare;
  const showSessionPanel = isSessionActive && !isInlineHostStarting && !isInlineHostWaiting;
  const liveShareInvite = isInlineHostWaiting && !statusStale ? status.invite.trim() : '';
  const shareInviteRemaining =
    isInlineHostWaiting && !statusStale ? formatInviteRemaining(status.inviteRemainingSecs) : '';
  const shareCopied = Boolean(liveShareInvite) && copiedShareInvite === liveShareInvite;
  const canMutateDesktop = desktop && hasStatus && !statusStale;
  const rightCard = resolveRightCardState({
    desktop,
    hasStatus,
    statusStale,
    networkMode,
    deskEnabled: prefs.deskEnabled,
    deskSyncing,
    deskSyncError,
    pollError,
    activePublicServer,
    isInlineHostStarting,
    isInlineHostWaiting,
    startingShare,
    deskAvailable: status.deskAvailable,
    deskConnected: status.deskConnected,
    deskNumber: status.deskNumber,
    deskPin: status.deskPin,
    deskRemainingSecs: status.deskRemainingSecs,
    deskError: status.deskError,
  });
  const liveDeskInvite =
    rightCard.mode === 'desk-ready' && !statusStale && !deskRotating && !deskSyncing
      ? formatDeskInvite(status.deskNumber, status.deskPin)
      : '';
  const liveDeskNumber =
    rightCard.mode === 'desk-ready' && !statusStale && !deskSyncing ? status.deskNumber : '';
  const deskInviteCopied = Boolean(liveDeskInvite) && copiedDeskInvite === liveDeskInvite;
  const deskIdCopied = Boolean(liveDeskNumber) && copiedDeskId === liveDeskNumber;
  const deskInviteRemaining =
    rightCard.mode === 'desk-ready' && !statusStale
      ? formatDeskRemaining(status.deskRemainingSecs)
      : '';
  const deskInviteRemainingAria =
    rightCard.mode === 'desk-ready' && !statusStale
      ? formatDeskRemainingAria(status.deskRemainingSecs)
      : '';
  const deskBusy = deskSyncing || deskRotating;
  const deskOfflineMessage = status.deskError || deskSyncError;

  useEffect(() => {
    if (shareCopyTimerRef.current !== null) {
      window.clearTimeout(shareCopyTimerRef.current);
      shareCopyTimerRef.current = null;
    }
    setCopiedShareInvite('');
  }, [liveShareInvite]);

  useEffect(() => {
    if (deskCopyTimerRef.current !== null) {
      window.clearTimeout(deskCopyTimerRef.current);
      deskCopyTimerRef.current = null;
    }
    setCopiedDeskInvite('');
  }, [liveDeskInvite]);

  useEffect(() => {
    if (deskIdCopyTimerRef.current !== null) {
      window.clearTimeout(deskIdCopyTimerRef.current);
      deskIdCopyTimerRef.current = null;
    }
    setCopiedDeskId('');
  }, [liveDeskNumber]);

  const handleStop = useCallback(async () => {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    setBusy(true);
    setActionError('');
    setApprovalError('');
    try {
      await stopSession();
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }, [desktop, refreshStatus]);

  const handleDismissResult = useCallback(async () => {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (isSessionActive) {
      return;
    }
    if (status.phase !== 'error' && !status.message.trim()) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await dismissResult(status.message);
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }, [desktop, isSessionActive, refreshStatus, status.message, status.phase]);

  async function handleWake(peer: SavedPeer) {
    if (busy || !canMutateDesktop || isSessionActive) return;
    setBusy(true);
    setWakeNotice('');
    setActionError('');
    try {
      const config = await loadWake(peer.id);
      if (!config.mac && !config.helper) {
        setWakeTarget(peer.id);
        openSettings('access');
        return;
      }
      setWakeNotice(await wakePeer(peer.id));
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    if (tab !== 'devices' || isSessionActive) setWakeNotice('');
    if (tab !== 'settings' || page !== 'access') setWakeTarget('');
  }, [tab, page, isSessionActive]);

  function openServiceSettings() {
    setActionError('');
    openSettings('network');
    window.setTimeout(() => {
      serviceInputRef.current?.focus();
    }, 0);
  }

  function applyPrimaryInput(raw: string, inputEl?: HTMLInputElement | null) {
    const parsed = parseDeskInvite(raw);
    if (parsed) {
      setViewerInvite(formatDeskNumber(parsed.deskNumber));
      setViewerPin(parsed.deskPin);
      setViewerInviteShown(false);
      setActionError('');
      return;
    }
    const nextKind = classifyConnectInput(raw);
    if (isLegacyConnectKind(nextKind)) {
      setViewerInvite(raw);
      setViewerPin('');
      return;
    }
    if (nextKind === 'desk-id') {
      const prevCaret = inputEl?.selectionStart ?? null;
      const digitsBeforeCaret =
        prevCaret !== null ? raw.slice(0, prevCaret).replace(/\D/g, '').length : null;
      const formatted = formatDeskNumberDraft(raw);
      setViewerInvite(formatted);
      if (inputEl && digitsBeforeCaret !== null) {
        let nextCaret = formatted.length;
        if (digitsBeforeCaret === 0) {
          nextCaret = 0;
        } else {
          let seen = 0;
          for (let i = 0; i < formatted.length; i++) {
            if (/\d/.test(formatted[i] ?? '')) {
              seen++;
              if (seen === digitsBeforeCaret) {
                nextCaret = i + 1;
                break;
              }
            }
          }
        }
        window.requestAnimationFrame(() => {
          if (document.activeElement === inputEl) {
            inputEl.setSelectionRange(nextCaret, nextCaret);
          }
        });
      }
      return;
    }
    setViewerInvite(raw);
  }

  function applyPinInput(raw: string) {
    const parsed = parseDeskInvite(raw);
    if (parsed) {
      setViewerInvite(formatDeskNumber(parsed.deskNumber));
      setViewerPin(parsed.deskPin);
      setViewerInviteShown(false);
      setActionError('');
      return;
    }
    setViewerPin(sanitizeDeskPinDraft(raw));
  }

  function handleConnectFieldPaste(ev: ClipboardEvent<HTMLInputElement>) {
    const pasted = ev.clipboardData?.getData('text') ?? '';
    const parsed = parseDeskInvite(pasted);
    if (parsed) {
      ev.preventDefault();
      setViewerInvite(formatDeskNumber(parsed.deskNumber));
      setViewerPin(parsed.deskPin);
      setViewerInviteShown(false);
      setActionError('');
      return;
    }
    const trimmed = pasted.trim();
    if (isLegacyConnectKind(classifyConnectInput(trimmed))) {
      ev.preventDefault();
      setViewerInvite(trimmed);
      setViewerPin('');
      setActionError('');
    }
  }

  function handleSetDeskEnabled(next: boolean) {
    setDeskSyncError('');
    if (!next) {
      setCopiedDeskInvite('');
      setCopiedDeskId('');
      setDeskPinHidden(false);
    }
    updatePrefs({ deskEnabled: next });
  }

  async function handleRetryDesk() {
    if (!desktop || deskBusy) return;
    setActionError('');
    if (!hasStatus) {
      await refreshStatus(false);
      return;
    }
    if (!status.deskAvailable || networkMode !== 'public' || !prefs.deskEnabled) {
      await refreshStatus(false);
      return;
    }
    lastDeskSyncRef.current = true;
    await syncDeskEnabled(true);
  }

  async function handleRotateDesk() {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (
      !hasStatus ||
      statusStale ||
      !status.deskAvailable ||
      networkMode !== 'public' ||
      !prefs.deskEnabled
    ) {
      return;
    }
    if (deskBusy) return;
    const seq = ++deskRotateSeqRef.current;
    setDeskRotating(true);
    setActionError('');
    setDeskSyncError('');
    setCopiedDeskInvite('');
    try {
      await rotateDesk();
      if (!mountedRef.current || seq !== deskRotateSeqRef.current) return;
      await refreshStatus(false);
    } catch (err) {
      if (!mountedRef.current || seq !== deskRotateSeqRef.current) return;
      setActionError(formatBackendError(err, status.deskPin ? [status.deskPin] : undefined));
    } finally {
      if (mountedRef.current && seq === deskRotateSeqRef.current) {
        setDeskRotating(false);
      }
    }
  }

  async function handleCopyDeskInvite() {
    const code = liveDeskInvite;
    if (!code || statusStale || deskBusy) return;
    const ok = await copyText(code);
    if (!mountedRef.current) return;
    if (!ok) {
      setActionError('无法复制到剪贴板，请手动复制。');
      return;
    }
    setCopiedDeskInvite(code);
    if (deskCopyTimerRef.current !== null) {
      window.clearTimeout(deskCopyTimerRef.current);
    }
    deskCopyTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current) setCopiedDeskInvite('');
      deskCopyTimerRef.current = null;
    }, 1800);
  }

  async function handleCopyDeskId() {
    const number = liveDeskNumber;
    if (!number || statusStale || deskSyncing) return;
    const ok = await copyText(number);
    if (!mountedRef.current) return;
    if (!ok) {
      setActionError('无法复制到剪贴板，请手动复制。');
      return;
    }
    setCopiedDeskId(number);
    if (deskIdCopyTimerRef.current !== null) {
      window.clearTimeout(deskIdCopyTimerRef.current);
    }
    deskIdCopyTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current) setCopiedDeskId('');
      deskIdCopyTimerRef.current = null;
    }, 1800);
  }

  async function handleConnect(ev: FormEvent) {
    ev.preventDefault();
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('连接状态已过期，请稍后重试。');
      return;
    }
    if (busy || isSessionActive || startingShare) return;
    let expectedPeer = '';
    if (selectedPeerId) {
      const matched = findSavedPeerById(status.peers, selectedPeerId);
      if (!matched) {
        setActionError('已选设备已移除。');
        return;
      }
      expectedPeer = matched.id;
    }
    const resolved = resolveConnectSubmission({
      rawTarget: viewerInvite,
      rawPin: viewerPin,
      networkMode,
      activePublicServer,
      hasValidPublicServer: Boolean(activePublicServer) && isValidWssUrl(activePublicServer),
      deskAvailable: status.deskAvailable,
      effectiveIdentity,
    });
    if (!resolved.ok) {
      setActionError(resolved.error);
      if (resolved.focus === 'pin') {
        pinInputRef.current?.focus();
      } else {
        inviteInputRef.current?.focus();
      }
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await startSession({
        role: 'viewer',
        invite: resolved.invite,
        server: resolved.server,
        quality: prefs.quality,
        hardware: prefs.hardware,
        relay: Boolean(resolved.server) && prefs.relay,
        pixelPerfect: prefs.pixelPerfect,
        clipboard: prefs.clipboard,
        identity: resolved.identity,
        expectedPeer,
      });
      setViewerInvite('');
      setViewerInviteShown(false);
      setViewerPin('');
      setViewerPinShown(false);
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err, resolved.secrets));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleShare(switchToConnect = false) {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('连接状态已过期，请稍后重试。');
      return;
    }
    if (busy || isSessionActive || startingShare) return;
    let server = '';
    if (networkMode === 'public') {
      if (!activePublicServer || !isValidWssUrl(activePublicServer)) {
        setActionError('请先配置公网服务，或切换至局域网。');
        return;
      }
      server = activePublicServer;
    }
    setBusy(true);
    setStartingShare(true);
    setActionError('');
    if (switchToConnect) {
      setTab('connect');
    }
    try {
      await startSession({
        role: 'host',
        invite: '',
        server,
        quality: prefs.quality,
        hardware: prefs.hardware,
        relay: Boolean(server) && prefs.relay,
        pixelPerfect: prefs.pixelPerfect,
        clipboard: false,
        identity: effectiveIdentity,
        expectedPeer: '',
      });
      await refreshStatus(false);
    } catch (err) {
      setActionError(
        formatBackendError(
          err,
          server && (hasCredentialPath(server) || isPrivateServiceAlias(server))
            ? server
            : undefined,
        ),
      );
    } finally {
      if (mountedRef.current) {
        setStartingShare(false);
        setBusy(false);
      }
    }
  }

  async function handleCopyShareInvite() {
    const code = liveShareInvite;
    if (!code || statusStale) return;
    const ok = await copyText(code);
    if (!mountedRef.current) return;
    if (!ok) {
      setActionError('无法复制到剪贴板，请手动复制。');
      return;
    }
    setCopiedShareInvite(code);
    if (shareCopyTimerRef.current !== null) {
      window.clearTimeout(shareCopyTimerRef.current);
    }
    shareCopyTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current) setCopiedShareInvite('');
      shareCopyTimerRef.current = null;
    }, 1800);
  }

  async function handlePasteInvite() {
    if (busy || isInlineHostActive) return;
    setActionError('');
    const text = await pasteText();
    if (text === null) {
      setActionError('无法读取剪贴板，请直接粘贴。');
      inviteInputRef.current?.focus();
      return;
    }
    const trimmed = text.trim();
    const parsed = parseDeskInvite(trimmed);
    if (parsed) {
      setViewerInvite(formatDeskNumber(parsed.deskNumber));
      setViewerPin(parsed.deskPin);
      setViewerInviteShown(false);
      return;
    }
    const kind = classifyConnectInput(trimmed);
    if (isLegacyConnectKind(kind)) {
      setViewerInvite(trimmed);
      setViewerPin('');
      return;
    }
    if (kind === 'desk-id') {
      setViewerInvite(formatDeskNumberDraft(trimmed));
      if (!viewerPin.trim()) {
        window.setTimeout(() => {
          pinInputRef.current?.focus();
        }, 0);
      }
      return;
    }
    setViewerInvite(trimmed);
  }

  async function handleApprove() {
    if (!desktop) {
      setApprovalError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    const expectedId = status.approvalId.trim();
    const expectedCode = status.checkCode.trim();
    const expectedPeerId = status.peerId;
    const expectedViewOnly = status.viewOnly;
    if (!expectedId || statusStale) {
      setApprovalError('连接状态已过期，请稍后重试。');
      return;
    }
    if (!expectedCode) {
      setApprovalError('核对码缺失，无法允许连接。');
      return;
    }
    const draftControl =
      !expectedViewOnly && approvalDraft.id === expectedId ? approvalDraft.control : false;
    const draftClipboard =
      !expectedViewOnly && approvalDraft.id === expectedId ? approvalDraft.clipboard : false;

    setBusy(true);
    setApprovalError('');
    try {
      const fresh = await refreshStatus(false);
      if (
        !fresh ||
        fresh.phase !== 'approval' ||
        fresh.role !== 'host' ||
        fresh.approvalId.trim() !== expectedId ||
        fresh.checkCode.trim() !== expectedCode ||
        fresh.peerId !== expectedPeerId ||
        fresh.viewOnly !== expectedViewOnly
      ) {
        setApprovalError('请求已失效或变更，请重新确认。');
        return;
      }
      const effectiveViewOnly = expectedViewOnly || fresh.viewOnly;
      await approveConnection(
        expectedId,
        effectiveViewOnly ? false : draftControl,
        effectiveViewOnly ? false : fresh.clipboardRequested && draftClipboard,
      );
      await refreshStatus(false);
    } catch (err) {
      setApprovalError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handlePinPeer(name: string, peerId: string) {
    if (!desktop) {
      throw new Error(PREVIEW_ACTION_MESSAGE);
    }
    if (statusStale) {
      throw new Error('连接状态已过期，请稍后重试。');
    }
    if (status.phase !== 'streaming' || !status.peerId || status.peerId !== peerId) {
      throw new Error('仅在已连接状态下可记住当前设备。');
    }
    const nextName = name.trim();
    if (!nextName) {
      throw new Error('请输入设备名称。');
    }
    const existing = findSavedPeerById(status.peers, peerId);
    if (existing) {
      if (existing.name === nextName) return;
      await renamePeer(peerId, nextName);
    } else {
      await pinPeer(nextName, peerId);
    }
    await refreshStatus(true);
  }

  function startRenamingPeer(peer: SavedPeer) {
    if (!canMutateDesktop) return;
    setConfirmDeleteKey('');
    setActionError('');
    setEditingPeer({ id: peer.id, name: peer.name });
  }

  function startConfirmDelete(key: string) {
    if (!canMutateDesktop) return;
    setEditingPeer(null);
    setActionError('');
    setConfirmDeleteKey(key);
  }

  async function handleSubmitRenamePeer(ev: FormEvent, peer: SavedPeer) {
    ev.preventDefault();
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    if (!editingPeer || editingPeer.id !== peer.id) return;
    const nextName = editingPeer.name.trim();
    if (!nextName) {
      setActionError('请输入设备名称。');
      renameInputRef.current?.focus();
      return;
    }
    if (nextName === peer.name) {
      setEditingPeer(null);
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await renamePeer(peer.id, nextName);
      if (mountedRef.current) setEditingPeer(null);
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleForgetPeer(peer: SavedPeer) {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await forgetPeer(peer.id);
      if (mountedRef.current) {
        setConfirmDeleteKey('');
        if (editingPeer?.id === peer.id) setEditingPeer(null);
      }
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  function handleSelectPeer(peer: SavedPeer) {
    if (canDialPeer(peer)) {
      void handleDialPeer(peer);
      return;
    }
    if (desktop && isPeerOnline(peer)) {
      return;
    }
    setSelectedPeerId(peer.id);
    setActionError('');
    setTab('connect');
    window.setTimeout(() => {
      inviteInputRef.current?.focus();
    }, 0);
  }

  useEffect(() => {
    setPendingConfirm(null);
  }, [
    tab,
    status.directory,
    status.defaultServer,
    status.phase,
    statusStale,
    serviceInput,
    directoryInput,
  ]);

  useEffect(() => {
    if (!pendingConfirm) return;
    confirmBannerRef.current?.scrollIntoView({ block: 'nearest' });
    const remaining = Math.max(0, pendingConfirm.expiresAt - Date.now());
    const timer = window.setTimeout(() => setPendingConfirm(null), remaining);
    return () => window.clearTimeout(timer);
  }, [pendingConfirm]);

  function confirmDirectoryReset(action: string, target: string, needed: boolean): boolean {
    if (!needed) {
      setPendingConfirm(null);
      return true;
    }
    const now = Date.now();
    const key = JSON.stringify([action, target, status.directory, status.defaultServer]);
    if (pendingConfirm && pendingConfirm.key === key && pendingConfirm.expiresAt > now) {
      setPendingConfirm(null);
      return true;
    }
    setActionError('');
    setPendingConfirm({ key, expiresAt: now + 15000 });
    return false;
  }

  async function handleSaveService(ev: FormEvent) {
    ev.preventDefault();
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    const trimmed = serviceInput.trim();
    if (!trimmed || !isValidWssUrl(trimmed)) {
      setActionError('请输入有效的 wss:// 服务器地址。');
      serviceInputRef.current?.focus();
      return;
    }
    // A bound private alias can outlive a missing profile file. An independent
    // directory may also be the suggested default without being bound to it.
    if (!confirmDirectoryReset('save-service', trimmed, isPrivateServiceAlias(status.directory))) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await setService(trimmed);
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      setExplicitServer('');
      if (fresh?.defaultServer) {
        setNetworkMode('public');
      }
      setServiceInput('');
    } catch (err) {
      if (mountedRef.current) {
        setActionError(
          formatBackendError(
            err,
            hasCredentialPath(trimmed) || isPrivateServiceAlias(trimmed) ? trimmed : undefined,
          ),
        );
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleClearService() {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    if (!confirmDirectoryReset('clear-service', '', isPrivateServiceAlias(status.directory))) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await setService('');
      await refreshStatus(false);
      if (!mountedRef.current) return;
      setExplicitServer('');
      setServiceInput('');
    } catch (err) {
      if (mountedRef.current) {
        setActionError(formatBackendError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleAddDevice(ev: FormEvent) {
    ev.preventDefault();
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    const name = newDeviceName.trim();
    const endpoint = newDeviceEndpoint.trim();
    if (!name) {
      setActionError('请输入服务器名称。');
      return;
    }
    if (!isValidWssUrl(endpoint)) {
      setActionError('请输入有效的 wss:// 服务器地址。');
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await rememberDevice(name, endpoint);
      setNewDeviceName('');
      setNewDeviceEndpoint('');
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      const nextDefault = fresh?.defaultServer.trim() ?? '';
      setExplicitServer(nextDefault === endpoint ? '' : endpoint);
      setNetworkMode('public');
    } catch (err) {
      setActionError(
        formatBackendError(
          err,
          hasCredentialPath(endpoint) || isPrivateServiceAlias(endpoint) ? endpoint : undefined,
        ),
      );
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleRemoveDevice(device: SavedDevice) {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await forgetDevice(device.name);
      if (mountedRef.current) {
        setConfirmDeleteKey('');
        if (explicitServer.trim() === device.endpoint.trim()) {
          setExplicitServer('');
        }
      }
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  function handleSelectDevice(device: SavedDevice) {
    const endpoint = device.endpoint.trim();
    if (!endpoint) return;
    setExplicitServer(endpoint === status.defaultServer.trim() ? '' : endpoint);
    setNetworkMode('public');
    setActionError('');
  }

  async function handleSaveDirectory(ev: FormEvent) {
    ev.preventDefault();
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    if (!effectiveIdentity) {
      setActionError('请先开启本机设备身份。');
      return;
    }
    const trimmed = directoryInput.trim();
    const validationErr = validateDirectoryUrl(trimmed);
    if (validationErr) {
      setActionError(validationErr);
      directoryInputRef.current?.focus();
      return;
    }
    const changing = Boolean(status.directory) && status.directory !== trimmed;
    if (!confirmDirectoryReset('save-directory', trimmed, changing)) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await setDirectory(trimmed);
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      if (fresh && !fresh.directory) {
        setActionError('在线目录保存未生效，请重试。');
        return;
      }
      const persisted = fresh ? fresh.directory : trimmed;
      lastSyncedDirectoryRef.current = persisted;
      setDirectoryInput(formatEditableDirectoryUrl(persisted));
      setDirectoryDirty(false);
    } catch (err) {
      if (mountedRef.current) {
        setActionError(
          formatBackendError(
            err,
            hasCredentialPath(trimmed) || isPrivateServiceAlias(trimmed) ? trimmed : undefined,
          ),
        );
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleUseConfiguredDirectory() {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    if (!effectiveIdentity) {
      setActionError('请先开启本机设备身份。');
      return;
    }
    const target = activePublicServer;
    if (!target) {
      setActionError('请先配置公网服务。');
      return;
    }
    const validationErr = validateDirectoryUrl(target);
    if (validationErr) {
      setActionError(validationErr);
      return;
    }
    const changing = Boolean(status.directory) && status.directory !== target;
    if (!confirmDirectoryReset('set-directory', target, changing)) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await setDirectory(target);
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      if (fresh && !fresh.directory) {
        setActionError('在线目录保存未生效，请重试。');
        return;
      }
      const persisted = fresh ? fresh.directory : target;
      lastSyncedDirectoryRef.current = persisted;
      setDirectoryInput(formatEditableDirectoryUrl(persisted));
      setDirectoryDirty(false);
    } catch (err) {
      if (mountedRef.current) {
        setActionError(
          formatBackendError(
            err,
            hasCredentialPath(target) || isPrivateServiceAlias(target) ? target : undefined,
          ),
        );
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleDisableDirectory() {
    if (!desktop) {
      setActionError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    if (!confirmDirectoryReset('clear-directory', '', !!status.directory)) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await setDirectory('');
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      if (fresh && fresh.directory) {
        setActionError('停用在线目录失败，请重试。');
        return;
      }
      const persisted = fresh ? fresh.directory : '';
      lastSyncedDirectoryRef.current = persisted;
      setDirectoryInput(formatEditableDirectoryUrl(persisted));
      setDirectoryDirty(false);
    } catch (err) {
      if (mountedRef.current) {
        setActionError(formatBackendError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleToggleIdentity(next: boolean) {
    if (next) {
      setActionError('');
      updatePrefs({ identity: true });
      return;
    }
    const mustDisableDirectory =
      desktop &&
      (!hasStatus || statusStale || Boolean(status.directory) || status.presence !== 'off');
    if (!mustDisableDirectory) {
      setActionError('');
      updatePrefs({ identity: false });
      return;
    }
    if (!hasStatus || statusStale) {
      setActionError('状态已过期，请稍后重试。');
      return;
    }
    if (!confirmDirectoryReset('disable-identity', '', mustDisableDirectory)) {
      return;
    }
    setBusy(true);
    setActionError('');
    try {
      await setDirectory('');
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      if (!fresh || fresh.directory !== '' || fresh.presence !== 'off') {
        setActionError('停用在线目录失败，已保留设备身份开启。');
        return;
      }
      lastSyncedDirectoryRef.current = '';
      setDirectoryInput('');
      setDirectoryDirty(false);
      updatePrefs({ identity: false });
    } catch (err) {
      if (mountedRef.current) {
        setActionError(formatBackendError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleDialPeer(peer: SavedPeer) {
    if (!desktop || busy || !hasStatus || statusStale || isSessionActive || startingShare) return;
    if (!status.directory || status.presence !== 'online' || !peer.online) return;
    setBusy(true);
    setActionError('');
    try {
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      if (!fresh) {
        setActionError('连接状态已过期，请稍后重试。');
        return;
      }
      if (fresh.phase !== 'idle' && fresh.phase !== 'error') {
        setActionError('当前已有活动会话。');
        return;
      }
      if (!fresh.directory || fresh.presence !== 'online') {
        setActionError('在线目录未连接，无法直连。');
        return;
      }
      const freshPeer = findSavedPeerById(fresh.peers, peer.id);
      if (!freshPeer || !freshPeer.online) {
        setActionError('目标设备已离线。');
        return;
      }
      await dialPeer({
        peerId: freshPeer.id,
        clipboard: prefs.clipboard,
        quality: prefs.quality,
        hardware: prefs.hardware,
        relay: prefs.relay,
        pixelPerfect: prefs.pixelPerfect,
      });
      if (!mountedRef.current) return;
      setViewerInvite('');
      setViewerInviteShown(false);
      setViewerPin('');
      setViewerPinShown(false);
      setTab('connect');
      await refreshStatus(false);
    } catch (err) {
      if (mountedRef.current) {
        setActionError(formatBackendError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  const handleCancelAccessConfirm = useCallback(() => {
    setPendingAccess(null);
    setAccessConfirmError('');
    window.setTimeout(() => {
      accessTriggerRef.current?.focus();
    }, 0);
  }, []);

  async function handleRevertPeerAccess(peerId: string, fromModal = false) {
    if (!desktop) {
      if (fromModal) {
        setAccessConfirmError(PREVIEW_ACTION_MESSAGE);
      } else {
        setActionError(PREVIEW_ACTION_MESSAGE);
      }
      return;
    }
    if (!hasStatus || statusStale) {
      if (fromModal) {
        setAccessConfirmError('状态已过期，请稍后重试。');
      } else {
        setActionError('状态已过期，请稍后重试。');
      }
      return;
    }
    if (busy) return;
    setBusy(true);
    setActionError('');
    if (fromModal) setAccessConfirmError('');
    try {
      await setPeerAccess(peerId, 'ask');
      await refreshStatus(false);
      if (mountedRef.current && fromModal) {
        setPendingAccess(null);
        setAccessConfirmError('');
        window.setTimeout(() => {
          accessTriggerRef.current?.focus();
        }, 0);
      }
    } catch (err) {
      if (mountedRef.current) {
        const msg = formatBackendError(err);
        if (fromModal) {
          setAccessConfirmError(msg);
        } else {
          setActionError(msg);
        }
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleConfirmPeerAccess() {
    if (!pendingAccess || busy) return;
    if (!desktop) {
      setAccessConfirmError(PREVIEW_ACTION_MESSAGE);
      return;
    }
    if (!hasStatus || statusStale) {
      setAccessConfirmError('状态已过期，请稍后重试。');
      return;
    }
    const expected = pendingAccess;
    setBusy(true);
    setAccessConfirmError('');
    try {
      const fresh = await refreshStatus(false);
      if (!mountedRef.current) return;
      if (!fresh) {
        setAccessConfirmError('状态已过期，请稍后重试。');
        return;
      }
      const freshPeer = findSavedPeerById(fresh.peers, expected.peerId);
      if (!freshPeer || freshPeer.name !== expected.peerName) {
        setAccessConfirmError('设备信息已变更，请重新确认。');
        return;
      }
      await setPeerAccess(freshPeer.id, expected.targetAccess);
      await refreshStatus(false);
      if (mountedRef.current) {
        setPendingAccess(null);
        setAccessConfirmError('');
        window.setTimeout(() => {
          accessTriggerRef.current?.focus();
        }, 0);
      }
    } catch (err) {
      if (mountedRef.current) {
        setAccessConfirmError(formatBackendError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  function handlePeerAccessSelect(
    peer: SavedPeer,
    nextRaw: string,
    triggerEl: HTMLSelectElement | null,
  ) {
    if (!canMutateDesktop) return;
    if (nextRaw !== 'ask' && nextRaw !== 'view' && nextRaw !== 'control') return;
    const nextAccess: PeerAccess = nextRaw;
    if (nextAccess === peer.access) return;
    setEditingPeer(null);
    setConfirmDeleteKey('');
    setActionError('');
    if (nextAccess === 'ask') {
      void handleRevertPeerAccess(peer.id, false);
      return;
    }
    accessTriggerRef.current = triggerEl;
    setAccessConfirmError('');
    setPendingAccess({
      peerId: peer.id,
      peerName: peer.name,
      currentAccess: peer.access,
      targetAccess: nextAccess,
    });
  }

  const showApprovalModal = status.phase === 'approval' && status.role === 'host';
  const showAccessConfirmModal = Boolean(pendingAccess) && !showApprovalModal;
  const directoryOnline =
    hasStatus && !statusStale && Boolean(status.directory) && status.presence === 'online';
  const isPeerOnline = (peer: SavedPeer) => directoryOnline && peer.online;
  const canDialPeer = (peer: SavedPeer) =>
    desktop && !busy && !isSessionActive && !startingShare && isPeerOnline(peer);
  const recentPeers = status.peers.slice(0, 3);
  const leftCardDisabled = busy || isInlineHostActive;
  const activeSelectedPeer = findSavedPeerById(status.peers, selectedPeerId);
  const selectedPeerMissing = Boolean(selectedPeerId) && !activeSelectedPeer;
  const connectInputKind = classifyConnectInput(viewerInvite);
  const showPinField = shouldShowPinField(viewerInvite, networkMode);
  const maskPrimaryInput =
    isLegacyConnectKind(connectInputKind) ||
    connectInputKind === 'desk-invite-invalid' ||
    (connectInputKind === 'empty' && networkMode === 'lan');
  const canSubmitConnect =
    canMutateDesktop &&
    !leftCardDisabled &&
    !selectedPeerMissing &&
    Boolean(viewerInvite.trim()) &&
    (connectInputKind !== 'desk-id' || Boolean(viewerPin.trim()));
  const publicServiceMissing =
    networkMode === 'public' && !activePublicServer && hasStatus && !status.deskAvailable;
  const activeServiceLabel = activePublicServer
    ? isPrivateServiceAlias(activePublicServer)
      ? '专属公网服务'
      : maskServerUrl(activePublicServer)
    : '';
  const activeDirectoryLabel = status.directory
    ? isPrivateServiceAlias(status.directory)
      ? '专属公网服务'
      : maskServerUrl(status.directory)
    : '';
  const showDefaultServiceRow =
    Boolean(status.defaultServer) &&
    !status.devices.some((dev) => dev.endpoint.trim() === status.defaultServer.trim());
  const canUseConfiguredDirectory =
    Boolean(activePublicServer) &&
    isValidDirectoryUrl(activePublicServer) &&
    status.directory.trim() !== activePublicServer;
  const presenceLabel = statusStale ? '状态过期' : PRESENCE_LABEL[status.presence];
  const presenceDotClass = statusStale
    ? 'status-dot is-warn'
    : status.presence === 'online'
      ? 'status-dot is-live'
      : status.presence === 'connecting'
        ? 'status-dot is-pulse'
        : status.presence === 'offline'
          ? 'status-dot is-err'
          : 'status-dot is-off';
  const approvalSavedPeer = findSavedPeerById(status.peers, status.peerId);
  const activeApprovalId = status.approvalId.trim();
  const approvalControl =
    !status.viewOnly && activeApprovalId.length > 0 && approvalDraft.id === activeApprovalId
      ? approvalDraft.control
      : false;
  const approvalClipboard =
    !status.viewOnly &&
    activeApprovalId.length > 0 &&
    approvalDraft.id === activeApprovalId &&
    status.clipboardRequested
      ? approvalDraft.clipboard
      : false;
  const deskSecretList = status.deskPin ? [status.deskPin] : undefined;
  const backendErrorText =
    hasStatus && !statusStale && status.phase === 'error'
      ? formatBackendError(status.message.trim() || '连接已中断。', deskSecretList)
      : '';
  const idleNoticeText =
    wakeNotice ||
    (hasStatus && !statusStale && status.phase === 'idle' && status.message.trim()
      ? formatBackendError(status.message.trim(), deskSecretList)
      : '');
  const serviceErrorText =
    hasStatus && !statusStale && status.serviceError
      ? formatBackendError(status.serviceError, deskSecretList)
      : '';
  const localErrorText = actionError || pollError;
  const bannerMessage = localErrorText || backendErrorText;
  const showIdleNotice = !bannerMessage && Boolean(idleNoticeText);
  const showServiceErrorBanner =
    Boolean(serviceErrorText) &&
    serviceErrorText !== bannerMessage &&
    serviceErrorText !== (showIdleNotice ? idleNoticeText : '');
  const resolvedDark = resolveTheme(prefs.theme) === 'dark';
  const compactPhaseLabel =
    isSessionActive && status.reconnecting ? '重连中' : COMPACT_PHASE[status.phase];
  const compactDotClass =
    status.phase === 'error'
      ? 'status-dot is-err'
      : isSessionActive && status.reconnecting
        ? 'status-dot is-warn'
        : status.phase === 'streaming'
          ? 'status-dot is-live'
          : 'status-dot is-pulse';

  return (
    <>
      <div
        className="app-shell"
        aria-hidden={showApprovalModal || showAccessConfirmModal || undefined}
      >
        <header className="topbar">
          <div className="brand">
            <IrisMark size={30} />
            <span className="brand-name">IrisDesk</span>
          </div>

          <nav className="nav-pills" aria-label="主导航">
            <button
              type="button"
              className={tab === 'connect' ? 'nav-pill is-active' : 'nav-pill'}
              onClick={() => setTab('connect')}
            >
              <Monitor size={15} />
              <span>连接</span>
            </button>
            <button
              type="button"
              className={tab === 'devices' ? 'nav-pill is-active' : 'nav-pill'}
              onClick={() => setTab('devices')}
            >
              <Laptop size={15} />
              <span>设备</span>
            </button>
            <button
              type="button"
              className={tab === 'settings' ? 'nav-pill is-active' : 'nav-pill'}
              onClick={() => setTab('settings')}
            >
              <Settings size={15} />
              <span>设置</span>
            </button>
          </nav>

          <div className="topbar-end">
            {isSessionActive ? (
              <div className="live-chip">
                <button
                  type="button"
                  className="live-chip-state"
                  onClick={() => setTab('connect')}
                >
                  <span className={compactDotClass} />
                  <span>{compactPhaseLabel}</span>
                </button>
                <button
                  type="button"
                  className="live-chip-stop"
                  disabled={!desktop || busy}
                  aria-label={status.reconnecting ? '取消重连' : '停止会话'}
                  onClick={() => void handleStop()}
                >
                  <Square size={11} fill="currentColor" />
                </button>
              </div>
            ) : null}
          </div>
        </header>

        <main className="app-body" ref={bodyRef}>
          <div className="stage">
            {bannerMessage ? (
              <div className="error-banner" role="alert">
                <div className="error-banner-text">
                  <AlertCircle size={17} />
                  <span>{bannerMessage}</span>
                </div>
                <button
                  type="button"
                  className="icon-btn-sm"
                  disabled={!localErrorText && (!desktop || busy)}
                  aria-label="关闭提示"
                  onClick={() => {
                    if (localErrorText) {
                      setActionError('');
                      setPollError('');
                      return;
                    }
                    void handleDismissResult();
                  }}
                >
                  <X size={15} />
                </button>
              </div>
            ) : null}

            {showIdleNotice ? (
              <div
                className="status-banner"
                role="status"
                aria-live="polite"
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 12,
                  padding: '10px 14px',
                  borderRadius: 14,
                  fontSize: 13,
                  lineHeight: 1.45,
                  border: resolvedDark
                    ? '1px solid rgba(255, 255, 255, 0.14)'
                    : '1px solid rgba(15, 23, 42, 0.12)',
                  background: resolvedDark
                    ? 'rgba(255, 255, 255, 0.07)'
                    : 'rgba(15, 23, 42, 0.04)',
                  color: 'inherit',
                }}
              >
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 10,
                    minWidth: 0,
                  }}
                >
                  <Info size={17} aria-hidden="true" style={{ flexShrink: 0, opacity: 0.78 }} />
                  <span>{idleNoticeText}</span>
                </div>
                <button
                  type="button"
                  className="icon-btn-sm"
                  disabled={!desktop || busy}
                  aria-label="关闭提示"
                  onClick={() => wakeNotice ? setWakeNotice('') : void handleDismissResult()}
                >
                  <X size={15} />
                </button>
              </div>
            ) : null}

            {pendingConfirm ? (
              <div className="error-banner" role="alert" ref={confirmBannerRef}>
                <div className="error-banner-text">
                  <AlertCircle size={17} />
                  <span>设备保留，免确认权限将重置，代发唤醒授权也会清除。请再次点击确认。</span>
                </div>
                <button type="button" className="btn btn-tonal-sm" onClick={() => setPendingConfirm(null)}>
                  取消
                </button>
              </div>
            ) : null}

            {showServiceErrorBanner ? (
              <div className="error-banner service-error-banner" role="alert">
                <div className="error-banner-text">
                  <AlertCircle size={17} />
                  <span>{serviceErrorText}</span>
                </div>
                {tab !== 'settings' ? (
                  <button
                    type="button"
                    className="btn btn-text-danger"
                    onClick={openServiceSettings}
                  >
                    前往设置
                  </button>
                ) : null}
              </div>
            ) : null}

            {tab === 'connect' ? (
              showSessionPanel ? (
                <SessionPanel
                  status={status}
                  busy={busy}
                  onStop={() => void handleStop()}
                  onCopyError={setActionError}
                  onTools={() => openSettings('session')}
                  onPinPeer={handlePinPeer}
                />
              ) : (
                <div className="connect-stage">
                  <div className="action-grid">
                    <form
                      className={
                        leftCardDisabled
                          ? 'hero-card hero-card-connect is-disabled'
                          : 'hero-card hero-card-connect'
                      }
                      onSubmit={(ev) => void handleConnect(ev)}
                    >
                      <div className="card-head">
                        <div className="icon-badge is-primary">
                          <Monitor size={20} />
                        </div>
                        <h1 className="card-title">远程连接</h1>
                      </div>

                      <div
                        className={
                          recentPeers.length > 0
                            ? 'connect-form-body is-compact'
                            : 'connect-form-body'
                        }
                      >
                        <div className="card-fields">
                          {activeSelectedPeer ? (
                            <div className="selected-peer-chip">
                              <div className="selected-peer-info">
                                <ShieldCheck size={15} />
                                <span className="selected-peer-name">
                                  {activeSelectedPeer.name}
                                </span>
                                <code className="peer-id-chip" title={activeSelectedPeer.id}>
                                  {formatShortPeerId(activeSelectedPeer.id)}
                                </code>
                              </div>
                              <button
                                type="button"
                                className="icon-btn-sm"
                                disabled={leftCardDisabled}
                                aria-label="清除已选设备"
                                onClick={() => setSelectedPeerId('')}
                              >
                                <X size={14} />
                              </button>
                            </div>
                          ) : selectedPeerMissing ? (
                            <div className="selected-peer-chip is-missing" role="status">
                              <div className="selected-peer-info">
                                <AlertCircle size={15} />
                                <span className="selected-peer-name">设备已移除</span>
                                <code className="peer-id-chip" title={selectedPeerId}>
                                  {formatShortPeerId(selectedPeerId)}
                                </code>
                              </div>
                              <button
                                type="button"
                                className="icon-btn-sm"
                                disabled={leftCardDisabled}
                                aria-label="清除已选设备"
                                onClick={() => {
                                  setSelectedPeerId('');
                                  setActionError('');
                                }}
                              >
                                <X size={14} />
                              </button>
                            </div>
                          ) : null}

                          <div className="field-group">
                            <label htmlFor="viewer-invite-input" className="field-caption">
                              {showPinField ? '设备 ID 或共享码' : '共享码'}
                            </label>
                            <div className="invite-field">
                              <input
                                ref={inviteInputRef}
                                id="viewer-invite-input"
                                type={maskPrimaryInput && !viewerInviteShown ? 'password' : 'text'}
                                className={
                                  connectInputKind === 'desk-id'
                                    ? 'invite-input is-desk-id'
                                    : 'invite-input'
                                }
                                value={viewerInvite}
                                disabled={leftCardDisabled}
                                onPaste={handleConnectFieldPaste}
                                onChange={(ev) =>
                                  applyPrimaryInput(ev.target.value, ev.currentTarget)
                                }
                                onKeyDown={(ev) => {
                                  if (
                                    ev.key === 'Enter' &&
                                    showPinField &&
                                    connectInputKind === 'desk-id' &&
                                    !viewerPin.trim()
                                  ) {
                                    ev.preventDefault();
                                    pinInputRef.current?.focus();
                                  }
                                }}
                                placeholder={showPinField ? '9 位设备 ID 或共享码' : '输入或粘贴共享码'}
                                autoComplete="off"
                                spellCheck={false}
                              />
                              {maskPrimaryInput ? (
                                <button
                                  type="button"
                                  className="icon-btn-sm"
                                  disabled={leftCardDisabled}
                                  aria-label={viewerInviteShown ? '隐藏共享码' : '显示共享码'}
                                  onClick={() => setViewerInviteShown((shown) => !shown)}
                                >
                                  {viewerInviteShown ? <EyeOff size={16} /> : <Eye size={16} />}
                                </button>
                              ) : viewerInvite ? (
                                <button
                                  type="button"
                                  className="icon-btn-sm"
                                  disabled={leftCardDisabled}
                                  aria-label="清空设备 ID"
                                  onClick={() => {
                                    setViewerInvite('');
                                    inviteInputRef.current?.focus();
                                  }}
                                >
                                  <X size={15} />
                                </button>
                              ) : null}
                              <button
                                type="button"
                                className="icon-btn-sm"
                                disabled={leftCardDisabled}
                                aria-label="粘贴设备 ID 或共享码"
                                onClick={() => void handlePasteInvite()}
                              >
                                <ClipboardPaste size={16} />
                              </button>
                            </div>
                          </div>

                          {showPinField ? (
                            <div className="field-group">
                              <label htmlFor="viewer-pin-input" className="field-caption">
                                临时验证码
                              </label>
                              <div className="invite-field">
                                <input
                                  ref={pinInputRef}
                                  id="viewer-pin-input"
                                  type={viewerPinShown ? 'text' : 'password'}
                                  className="invite-input is-desk-pin"
                                  value={viewerPin}
                                  disabled={leftCardDisabled}
                                  onPaste={handleConnectFieldPaste}
                                  onChange={(ev) => applyPinInput(ev.target.value)}
                                  placeholder="10 位验证码"
                                  autoComplete="off"
                                  autoCorrect="off"
                                  autoCapitalize="characters"
                                  spellCheck={false}
                                />
                                <button
                                  type="button"
                                  className="icon-btn-sm"
                                  disabled={leftCardDisabled}
                                  aria-label={viewerPinShown ? '隐藏临时验证码' : '显示临时验证码'}
                                  onClick={() => setViewerPinShown((shown) => !shown)}
                                >
                                  {viewerPinShown ? <EyeOff size={16} /> : <Eye size={16} />}
                                </button>
                              </div>
                            </div>
                          ) : null}
                        </div>

                        <button
                          type="submit"
                          className="btn btn-filled btn-block"
                          disabled={!canSubmitConnect}
                        >
                          连接
                        </button>
                      </div>

                      {recentPeers.length > 0 ? (
                        <div className="recent-peers-section">
                          <div className="recent-peers-head">
                            <span className="recent-peers-title">最近连接</span>
                            <button
                              type="button"
                              className="recent-peers-all"
                              disabled={leftCardDisabled}
                              onClick={() => setTab('devices')}
                            >
                              全部设备
                            </button>
                          </div>
                          <ul className="recent-peers-list">
                            {recentPeers.map((peer) => {
                              const online = isPeerOnline(peer);
                              const dialable = canDialPeer(peer);
                              return (
                                <li key={peer.id} className="recent-peer-item">
                                  <button
                                    type="button"
                                    className={
                                      online ? 'recent-peer-btn is-online' : 'recent-peer-btn'
                                    }
                                    disabled={!dialable}
                                    aria-label={`连接 ${peer.name}`}
                                    onClick={() => void handleDialPeer(peer)}
                                  >
                                    <span className="recent-peer-main">
                                      <span
                                        className={
                                          online ? 'status-dot is-live' : 'status-dot is-off'
                                        }
                                        aria-hidden="true"
                                      />
                                      <span className="recent-peer-name">{peer.name}</span>
                                    </span>
                                    <span
                                      className={
                                        online
                                          ? 'recent-peer-action is-online'
                                          : 'recent-peer-action'
                                      }
                                    >
                                      {online ? '连接' : '离线'}
                                    </span>
                                  </button>
                                </li>
                              );
                            })}
                          </ul>
                        </div>
                      ) : null}
                    </form>

                    <section
                      className={
                        isInlineHostActive
                          ? 'hero-card hero-card-share is-hosting'
                          : rightCard.mode === 'desk-ready'
                            ? 'hero-card hero-card-share is-desk-ready'
                            : 'hero-card hero-card-share'
                      }
                      aria-live="polite"
                    >
                      <div className="card-head-split">
                        <div className="card-head">
                          <div className="icon-badge is-tertiary">
                            <Radio size={20} />
                          </div>
                          <h2 className="card-title">共享本机</h2>
                        </div>
                        {rightCard.mode === 'legacy-waiting' ||
                        rightCard.mode === 'legacy-starting' ? (
                          <span className="presence-pill">
                            <span
                              className={
                                statusStale ? 'status-dot is-warn' : 'status-dot is-pulse'
                              }
                            />
                            <span>
                              {statusStale
                                ? '状态过期'
                                : rightCard.mode === 'legacy-waiting'
                                  ? '等待连接'
                                  : '生成中'}
                            </span>
                          </span>
                        ) : rightCard.mode === 'desk-ready' ? (
                          <span className="presence-pill">
                            <span className="status-dot is-live" />
                            <span>在线</span>
                          </span>
                        ) : rightCard.mode === 'desk-connecting' ||
                          rightCard.mode === 'desk-updating' ||
                          rightCard.mode === 'booting' ? (
                          <span className="presence-pill">
                            <span className="status-dot is-pulse" />
                            <span>
                              {rightCard.mode === 'desk-updating' ? '更新中' : '连接中'}
                            </span>
                          </span>
                        ) : rightCard.mode === 'desk-offline' ||
                          rightCard.mode === 'boot-offline' ? (
                          <span className="presence-pill">
                            <span className="status-dot is-err" />
                            <span>离线</span>
                          </span>
                        ) : rightCard.mode === 'desk-stale' ? (
                          <span className="presence-pill">
                            <span className="status-dot is-warn" />
                            <span>状态过期</span>
                          </span>
                        ) : rightCard.mode === 'desk-paused' ? (
                          <span className="presence-pill">
                            <span className="status-dot is-off" />
                            <span>已暂停</span>
                          </span>
                        ) : null}
                      </div>

                      {rightCard.mode === 'legacy-waiting' ? (
                        <>
                          <div className="share-hosting-body">
                            <div className="share-code-box">
                              <div className="share-code-head">
                                <span className="field-caption">共享码</span>
                                <span className="share-network-tag">
                                  {status.server.trim() ? <Globe size={11} /> : <Wifi size={11} />}
                                  <span>{status.server.trim() ? '公网' : '局域网'}</span>
                                </span>
                              </div>
                              {liveShareInvite ? (
                                <div className="share-code-value">{liveShareInvite}</div>
                              ) : (
                                <div className="share-code-placeholder">
                                  {statusStale ? '连接状态已过期' : '正在生成共享码…'}
                                </div>
                              )}
                            </div>

                            <div className="share-waiting-row">
                              <div className="share-progress-track" aria-hidden="true">
                                <div className="share-progress-bar" />
                              </div>
                              <div className="share-waiting-label">
                                <span
                                  className={
                                    statusStale ? 'status-dot is-warn' : 'status-dot is-pulse'
                                  }
                                />
                                <span>
                                  {statusStale
                                    ? '等待状态同步'
                                    : shareInviteRemaining
                                      ? `等待对方连接 · 剩余 ${shareInviteRemaining}`
                                      : '等待对方连接'}
                                </span>
                              </div>
                            </div>
                          </div>

                          <div className="share-hosting-actions">
                            <button
                              type="button"
                              className="btn btn-filled"
                              disabled={statusStale || !liveShareInvite}
                              onClick={() => void handleCopyShareInvite()}
                            >
                              {shareCopied ? <Check size={15} /> : <Copy size={15} />}
                              <span>{shareCopied ? '已复制' : '复制共享码'}</span>
                            </button>
                            <button
                              type="button"
                              className="btn btn-danger"
                              disabled={!desktop || busy}
                              onClick={() => void handleStop()}
                            >
                              <Square size={13} fill="currentColor" />
                              <span>停止</span>
                            </button>
                          </div>
                        </>
                      ) : rightCard.mode === 'legacy-starting' ? (
                        <>
                          <div className="share-hosting-body is-starting">
                            <div className="share-halo">
                              <IrisMark size={40} />
                            </div>
                            <div className="share-waiting-row">
                              <div className="share-progress-track" aria-hidden="true">
                                <div className="share-progress-bar" />
                              </div>
                              <div className="share-waiting-label">
                                <span className="status-dot is-pulse" />
                                <span>正在生成共享码</span>
                              </div>
                            </div>
                          </div>

                          <button
                            type="button"
                            className="btn btn-danger btn-block"
                            disabled={!desktop || busy}
                            onClick={() => void handleStop()}
                          >
                            <Square size={13} fill="currentColor" />
                            <span>取消</span>
                          </button>
                        </>
                      ) : rightCard.mode === 'desk-ready' ? (
                        <>
                          <div className="desk-ready-body">
                            <div className="desk-credential-card is-id">
                              <div className="desk-credential-head">
                                <span className="field-caption">设备 ID</span>
                                <button
                                  type="button"
                                  className="icon-btn-sm"
                                  disabled={statusStale || deskSyncing || !liveDeskNumber}
                                  aria-label={deskIdCopied ? '已复制设备 ID' : '复制设备 ID'}
                                  onClick={() => void handleCopyDeskId()}
                                >
                                  {deskIdCopied ? <Check size={14} /> : <Copy size={14} />}
                                </button>
                              </div>
                              <div
                                className="desk-id-value"
                                aria-label={formatDeskNumber(status.deskNumber)}
                              >
                                <span className="desk-id-group">
                                  {status.deskNumber.slice(0, 3)}
                                </span>
                                <span className="desk-id-group">
                                  {status.deskNumber.slice(3, 6)}
                                </span>
                                <span className="desk-id-group">
                                  {status.deskNumber.slice(6, 9)}
                                </span>
                              </div>
                            </div>

                            <div className="desk-credential-card is-pin">
                              <div className="desk-credential-head">
                                <span className="field-caption">临时验证码</span>
                                <div className="desk-pin-meta">
                                  {deskInviteRemaining ? (
                                    <span
                                      className="desk-ttl-pill"
                                      role="timer"
                                      aria-live="off"
                                      aria-label={deskInviteRemainingAria}
                                    >
                                      <Clock size={12} aria-hidden="true" />
                                      <span aria-hidden="true">{deskInviteRemaining}</span>
                                    </span>
                                  ) : null}
                                  <button
                                    type="button"
                                    className="icon-btn-sm"
                                    aria-label={
                                      deskPinHidden ? '显示临时验证码' : '隐藏临时验证码'
                                    }
                                    onClick={() => setDeskPinHidden((hidden) => !hidden)}
                                  >
                                    {deskPinHidden ? <Eye size={14} /> : <EyeOff size={14} />}
                                  </button>
                                  <button
                                    type="button"
                                    className="icon-btn-sm"
                                    disabled={deskBusy || statusStale}
                                    aria-label="刷新临时验证码"
                                    onClick={() => void handleRotateDesk()}
                                  >
                                    <RefreshCw
                                      size={14}
                                      className={deskRotating ? 'desk-spin' : undefined}
                                    />
                                  </button>
                                </div>
                              </div>
                              <div className="desk-pin-value">
                                {deskPinHidden ? (
                                  <span className="desk-pin-masked" aria-label="验证码已隐藏">
                                    ••••• •••••
                                  </span>
                                ) : (
                                  <span className="desk-pin-groups">
                                    <span className="desk-pin-group">
                                      {status.deskPin.slice(0, 5)}
                                    </span>
                                    <span className="desk-pin-group">
                                      {status.deskPin.slice(5, 10)}
                                    </span>
                                  </span>
                                )}
                              </div>
                            </div>
                          </div>

                          <div className="desk-actions">
                            <button
                              type="button"
                              className="btn btn-filled"
                              disabled={statusStale || deskBusy || !liveDeskInvite}
                              onClick={() => void handleCopyDeskInvite()}
                            >
                              {deskInviteCopied ? <Check size={15} /> : <Copy size={15} />}
                              <span>{deskInviteCopied ? '已复制' : '复制连接信息'}</span>
                            </button>
                            <button
                              type="button"
                              className="btn btn-tonal-subtle"
                              onClick={() => handleSetDeskEnabled(false)}
                            >
                              <Pause size={14} />
                              <span>暂停</span>
                            </button>
                          </div>
                        </>
                      ) : rightCard.mode === 'booting' ? (
                        <div className="share-hosting-body is-starting">
                          <div className="share-halo">
                            <IrisMark size={40} />
                          </div>
                          <div className="share-waiting-row">
                            <div className="share-progress-track" aria-hidden="true">
                              <div className="share-progress-bar" />
                            </div>
                            <div className="share-waiting-label">
                              <span className="status-dot is-pulse" />
                              <span>正在连接</span>
                            </div>
                          </div>
                        </div>
                      ) : rightCard.mode === 'boot-offline' ? (
                        <>
                          <div className="desk-state-body">
                            <div className="share-halo is-muted">
                              <WifiOff size={28} />
                            </div>
                            <div className="share-waiting-label">
                              <span className="status-dot is-err" />
                              <span>离线 · 自动重试中</span>
                            </div>
                          </div>
                          <button
                            type="button"
                            className="btn btn-tonal btn-block"
                            onClick={() => void handleRetryDesk()}
                          >
                            <RefreshCw size={15} />
                            <span>重试</span>
                          </button>
                        </>
                      ) : rightCard.mode === 'desk-connecting' ||
                        rightCard.mode === 'desk-updating' ? (
                        <>
                          <div className="share-hosting-body is-starting">
                            <div className="share-halo">
                              <IrisMark size={40} />
                            </div>
                            <div className="share-waiting-row">
                              <div className="share-progress-track" aria-hidden="true">
                                <div className="share-progress-bar" />
                              </div>
                              <div className="share-waiting-label">
                                <span className="status-dot is-pulse" />
                                <span>
                                  {rightCard.mode === 'desk-updating'
                                    ? '正在更新验证码'
                                    : '正在连接'}
                                </span>
                              </div>
                            </div>
                          </div>
                          <div className="desk-actions">
                            {rightCard.mode === 'desk-updating' ? (
                              <button
                                type="button"
                                className="btn btn-tonal"
                                disabled={deskBusy || statusStale}
                                onClick={() => void handleRotateDesk()}
                              >
                                <RefreshCw
                                  size={15}
                                  className={deskRotating ? 'desk-spin' : undefined}
                                />
                                <span>刷新</span>
                              </button>
                            ) : (
                              <button
                                type="button"
                                className="btn btn-tonal"
                                disabled={deskBusy}
                                onClick={() => void handleRetryDesk()}
                              >
                                <RefreshCw
                                  size={15}
                                  className={deskSyncing ? 'desk-spin' : undefined}
                                />
                                <span>重试</span>
                              </button>
                            )}
                            <button
                              type="button"
                              className="btn btn-tonal-subtle"
                              onClick={() => handleSetDeskEnabled(false)}
                            >
                              <Pause size={14} />
                              <span>暂停</span>
                            </button>
                          </div>
                        </>
                      ) : rightCard.mode === 'desk-offline' ||
                        rightCard.mode === 'desk-stale' ? (
                        <>
                          <div className="desk-state-body">
                            <div className="share-halo is-muted">
                              <WifiOff size={28} />
                            </div>
                            <div className="share-waiting-label">
                              <span
                                className={
                                  rightCard.mode === 'desk-stale'
                                    ? 'status-dot is-warn'
                                    : 'status-dot is-err'
                                }
                              />
                              <span>
                                {rightCard.mode === 'desk-stale'
                                  ? '等待状态同步'
                                  : '离线 · 自动重试中'}
                              </span>
                            </div>
                            {rightCard.mode === 'desk-offline' && deskOfflineMessage ? (
                              <div className="desk-error-line" title={deskOfflineMessage}>
                                {deskOfflineMessage}
                              </div>
                            ) : null}
                          </div>
                          <div className="desk-actions">
                            <button
                              type="button"
                              className="btn btn-tonal"
                              disabled={deskBusy}
                              onClick={() => void handleRetryDesk()}
                            >
                              <RefreshCw
                                size={15}
                                className={deskSyncing ? 'desk-spin' : undefined}
                              />
                              <span>重试</span>
                            </button>
                            <button
                              type="button"
                              className="btn btn-tonal-subtle"
                              onClick={() => handleSetDeskEnabled(false)}
                            >
                              <Pause size={14} />
                              <span>暂停</span>
                            </button>
                          </div>
                        </>
                      ) : rightCard.mode === 'desk-paused' ? (
                        <>
                          <div className="share-visual">
                            <div className="share-halo is-paused">
                              <IrisMark size={44} />
                            </div>
                          </div>
                          <button
                            type="button"
                            className="btn btn-tonal btn-block"
                            onClick={() => handleSetDeskEnabled(true)}
                          >
                            <Play size={14} fill="currentColor" />
                            <span>恢复</span>
                          </button>
                        </>
                      ) : (
                        <>
                          <div className="share-visual">
                            <div className="share-halo">
                              <IrisMark size={44} />
                            </div>
                          </div>
                          <div className="share-idle-actions">
                            <button
                              type="button"
                              className="btn btn-tonal btn-block"
                              disabled={publicServiceMissing || !canMutateDesktop || busy}
                              onClick={() => void handleShare()}
                            >
                              生成共享码
                            </button>
                            {rightCard.showSelfHostedSettingsLink ? (
                              <button
                                type="button"
                                className="btn btn-text-sm share-settings-entry"
                                onClick={openServiceSettings}
                              >
                                <Settings size={14} />
                                <span>配置公网服务</span>
                              </button>
                            ) : null}
                          </div>
                        </>
                      )}
                    </section>
                  </div>
                </div>
              )
            ) : null}

            {tab === 'devices' ? (
              <div className="devices-stage">
                <section className="panel-card" aria-labelledby="saved-peers-heading">
                  <div className="section-head">
                    <div className="section-head-title">
                      <div className="icon-badge-sm is-primary">
                        <Laptop size={16} />
                      </div>
                      <h2 id="saved-peers-heading" className="section-title">
                        设备
                      </h2>
                    </div>
                    <div className="section-head-end">
                      <button
                        type="button"
                        className="presence-pill is-interactive"
                        onClick={() => openSettings('network')}
                      >
                        <span className={presenceDotClass} />
                        <span>{presenceLabel}</span>
                      </button>
                      {status.peers.length > 0 ? (
                        <span className="section-count">{status.peers.length}</span>
                      ) : null}
                    </div>
                  </div>

                  {status.peers.length === 0 ? (
                    <div className="empty-state is-compact">
                      <Laptop size={22} />
                      <span>暂无已记住设备</span>
                    </div>
                  ) : (
                    <ul className="device-list">
                      {status.peers.map((peer) => {
                        const active = selectedPeerId === peer.id;
                        const online = isPeerOnline(peer);
                        const dialable = canDialPeer(peer);
                        const isEditing = editingPeer?.id === peer.id;
                        const isConfirming = confirmDeleteKey === `peer:${peer.id}`;
                        const peerEndpointTrimmed = peer.endpoint.trim();
                        const peerEndpointTitle = peerEndpointTrimmed
                          ? isPrivateServiceAlias(peerEndpointTrimmed)
                            ? '公网'
                            : maskServerUrl(peerEndpointTrimmed)
                          : '局域网';
                        return (
                          <li
                            key={peer.id}
                            className={
                              active ? 'device-row peer-row is-active' : 'device-row peer-row'
                            }
                          >
                            {isEditing ? (
                              <form
                                className="inline-edit-form"
                                onSubmit={(ev) => void handleSubmitRenamePeer(ev, peer)}
                              >
                                <input
                                  ref={renameInputRef}
                                  type="text"
                                  className="m3-input m3-input-sm"
                                  value={editingPeer.name}
                                  onChange={(ev) =>
                                    setEditingPeer({ id: peer.id, name: ev.target.value })
                                  }
                                  onKeyDown={(ev) => {
                                    if (ev.key === 'Escape') setEditingPeer(null);
                                  }}
                                  placeholder="设备名称"
                                  aria-label="设备名称"
                                  autoComplete="off"
                                  disabled={busy || !canMutateDesktop}
                                />
                                <button
                                  type="submit"
                                  className="icon-btn-sm is-confirm"
                                  disabled={busy || !canMutateDesktop || !editingPeer.name.trim()}
                                  aria-label="保存名称"
                                >
                                  <Check size={15} />
                                </button>
                                <button
                                  type="button"
                                  className="icon-btn-sm"
                                  disabled={busy}
                                  aria-label="取消重命名"
                                  onClick={() => setEditingPeer(null)}
                                >
                                  <X size={15} />
                                </button>
                              </form>
                            ) : (
                              <>
                                <button
                                  type="button"
                                  className="peer-select"
                                  onClick={() => handleSelectPeer(peer)}
                                >
                                  <span className="peer-select-leading">
                                    <span
                                      className={
                                        online ? 'status-dot is-live' : 'status-dot is-off'
                                      }
                                      aria-hidden="true"
                                    />
                                    <span className="peer-select-main">
                                      <span className="peer-name-line">
                                        <span className="device-name">{peer.name}</span>
                                        <span
                                          className={
                                            online ? 'peer-state is-online' : 'peer-state'
                                          }
                                        >
                                          {online ? '在线' : '离线'}
                                        </span>
                                      </span>
                                      <span className="peer-id-text" title={peer.id}>
                                        {formatShortPeerId(peer.id)}
                                      </span>
                                    </span>
                                  </span>
                                  <span className="peer-endpoint-pill" title={peerEndpointTitle}>
                                    {peerEndpointTrimmed ? (
                                      <Globe size={11} />
                                    ) : (
                                      <Wifi size={11} />
                                    )}
                                    <span>{formatServerHost(peerEndpointTrimmed)}</span>
                                  </span>
                                </button>
                                <div className="peer-row-controls">
                                  <div className="row-actions">
                                    {isConfirming ? (
                                      <>
                                        <button
                                          type="button"
                                          className="btn btn-text-sm"
                                          disabled={busy}
                                          onClick={() => setConfirmDeleteKey('')}
                                        >
                                          取消
                                        </button>
                                        <button
                                          type="button"
                                          className="btn btn-danger btn-xs"
                                          disabled={busy || !canMutateDesktop}
                                          onClick={() => void handleForgetPeer(peer)}
                                        >
                                          移除
                                        </button>
                                      </>
                                    ) : (
                                      <>
                                        <button
                                          type="button"
                                          className={
                                            online
                                              ? 'btn btn-filled btn-xs'
                                              : 'btn btn-tonal-sm btn-xs'
                                          }
                                          disabled={!dialable}
                                          aria-label={`连接 ${peer.name}`}
                                          onClick={() => void handleDialPeer(peer)}
                                        >
                                          连接
                                        </button>
                                        {!online && (
                                          <QuickWake
                                            name={peer.name}
                                            disabled={busy || !canMutateDesktop || isSessionActive}
                                            onWake={() => void handleWake(peer)}
                                          />
                                        )}
                                        <button
                                          type="button"
                                          className="icon-btn-sm"
                                          disabled={busy || !canMutateDesktop}
                                          aria-label={`重命名 ${peer.name}`}
                                          onClick={() => startRenamingPeer(peer)}
                                        >
                                          <Pencil size={15} />
                                        </button>
                                        <button
                                          type="button"
                                          className="icon-btn-sm is-danger"
                                          disabled={busy || !canMutateDesktop}
                                          aria-label={`移除 ${peer.name}`}
                                          onClick={() => startConfirmDelete(`peer:${peer.id}`)}
                                        >
                                          <Trash2 size={15} />
                                        </button>
                                      </>
                                    )}
                                  </div>
                                </div>
                              </>
                            )}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </section>
              </div>
            ) : null}

            {tab === 'settings' ? (
              <SettingsFrame
                page={page}
                live={sessionToolsAvailable}
                onPage={(next) => {
                  setPage(next);
                  setPendingConfirm(null);
                }}
              >
                {page === 'general' && (
                  <>
                    <section className="panel-card settings-list">
                      <div className="setting-row">
                        <span className="setting-label">外观</span>
                        <Segmented
                          value={prefs.theme}
                          options={THEME_OPTIONS}
                          ariaLabel="外观"
                          onChange={(theme) => updatePrefs({ theme })}
                        />
                      </div>
                    </section>
                    {desktop && desktopSettings && (
                      <section className="panel-card settings-list">
                        <div className="setting-row">
                          <span className="setting-label">
                            {typeof navigator !== 'undefined' && /Mac/i.test(navigator.userAgent)
                              ? '关闭窗口后留在菜单栏'
                              : '关闭窗口后留在托盘'}
                          </span>
                          <Switch
                            checked={desktopSettings.background}
                            disabled={changingSetting || !desktopSettings.trayAvailable}
                            ariaLabel={
                              typeof navigator !== 'undefined' && /Mac/i.test(navigator.userAgent)
                                ? '关闭窗口后留在菜单栏'
                                : '关闭窗口后留在托盘'
                            }
                            onChange={(enabled) => void changeDesktopSetting('background', enabled)}
                          />
                        </div>
                        <div className="setting-row">
                          <span className="setting-label">登录时自动启动</span>
                          <Switch
                            checked={desktopSettings.autostart === true}
                            disabled={changingSetting || desktopSettings.autostart == null}
                            ariaLabel="登录时自动启动"
                            onChange={(enabled) => void changeDesktopSetting('autostart', enabled)}
                          />
                        </div>
                        <div className="setting-row">
                          <span className="setting-label">连接请求系统通知</span>
                          <Switch
                            checked={desktopSettings.notifications}
                            disabled={changingSetting}
                            ariaLabel="连接请求系统通知"
                            onChange={(enabled) => void changeDesktopSetting('notifications', enabled)}
                          />
                        </div>
                        <div className="setting-row">
                          {desktopSettings.awakeFailed ? (
                            <div style={{ display: 'flex', flexDirection: 'column', flex: 1, minWidth: 0, gap: '2px' }}>
                              <span className="setting-label">屏幕共享时防止休眠</span>
                              <span
                                role="alert"
                                style={{
                                  fontSize: '0.75rem',
                                  lineHeight: 1.4,
                                  color: 'var(--md-sys-color-error, var(--error, var(--danger, #d93025)))',
                                }}
                              >
                                未能阻止系统休眠
                              </span>
                            </div>
                          ) : (
                            <span className="setting-label">屏幕共享时防止休眠</span>
                          )}
                          <Switch
                            checked={desktopSettings.keepAwake}
                            disabled={changingSetting}
                            ariaLabel="屏幕共享时防止休眠"
                            onChange={(enabled) => void changeDesktopSetting('keepAwake', enabled)}
                          />
                        </div>
                      </section>
                    )}
                  </>
                )}
                {page === 'network' && (
                  <>
                    <section className="panel-card settings-list">
                      <div className="setting-row">
                        <span className="setting-label">网络模式</span>
                        <div className="mode-segmented" role="radiogroup" aria-label="网络模式">
                          <button
                            type="button"
                            role="radio"
                            aria-checked={networkMode === 'public'}
                            disabled={busy || isSessionActive}
                            className={networkMode === 'public' ? 'mode-seg-btn is-active' : 'mode-seg-btn'}
                            onClick={() => {
                              setNetworkMode('public');
                              saveNetworkMode('public');
                              setActionError('');
                            }}
                          >
                            <Globe size={13} />
                            <span>公网</span>
                          </button>
                          <button
                            type="button"
                            role="radio"
                            aria-checked={networkMode === 'lan'}
                            disabled={busy || isSessionActive}
                            className={networkMode === 'lan' ? 'mode-seg-btn is-active' : 'mode-seg-btn'}
                            onClick={() => {
                              setNetworkMode('lan');
                              saveNetworkMode('lan');
                              setActionError('');
                            }}
                          >
                            <Wifi size={13} />
                            <span>局域网</span>
                          </button>
                        </div>
                      </div>
                      {status.deskAvailable ? (
                        <div className="setting-row">
                          <span className="setting-label">临时协助</span>
                          <Switch
                            checked={prefs.deskEnabled}
                            ariaLabel="临时协助"
                            onChange={(enabled) => handleSetDeskEnabled(enabled)}
                          />
                        </div>
                      ) : null}
                      <div className="setting-row">
                        <span className="setting-label">强制中继</span>
                        <Switch
                          checked={prefs.relay}
                          ariaLabel="强制中继"
                          onChange={(relay) => updatePrefs({ relay })}
                        />
                      </div>
                    </section>
                    <section className="panel-card" aria-labelledby="public-service-heading">
                      <div className="section-head">
                        <div className="section-head-title">
                          <div className="icon-badge-sm is-primary">
                            <Globe size={16} />
                          </div>
                          <h2 id="public-service-heading" className="section-title">
                            公网服务
                          </h2>
                        </div>
                        <span
                          className={activeServiceLabel ? 'service-pill' : 'service-pill is-empty'}
                        >
                          {activeServiceLabel ? <Globe size={12} /> : null}
                          <span>{activeServiceLabel || '未配置'}</span>
                        </span>
                      </div>

                      <form className="directory-form" onSubmit={(ev) => void handleSaveService(ev)}>
                        <div className="directory-field">
                          <input
                            ref={serviceInputRef}
                            id="service-url-input"
                            type="text"
                            className="directory-input"
                            value={serviceInput}
                            onChange={(ev) => setServiceInput(ev.target.value)}
                            placeholder="wss://..."
                            aria-label="默认公网服务地址"
                            autoComplete="off"
                            spellCheck={false}
                            disabled={busy || !canMutateDesktop}
                          />
                          {serviceInput ? (
                            <button
                              type="button"
                              className="icon-btn-sm"
                              aria-label="清空服务地址"
                              disabled={busy}
                              onClick={() => {
                                setServiceInput('');
                                serviceInputRef.current?.focus();
                              }}
                            >
                              <X size={15} />
                            </button>
                          ) : null}
                        </div>
                        <button
                          type="submit"
                          className="btn btn-filled"
                          disabled={busy || !canMutateDesktop || !serviceInput.trim()}
                        >
                          保存
                        </button>
                        <button
                          type="button"
                          className="btn btn-tonal-sm"
                          disabled={
                            busy ||
                            !canMutateDesktop ||
                            (!status.defaultServer && !explicitServer)
                          }
                          onClick={() => void handleClearService()}
                        >
                          清除
                        </button>
                      </form>

                      <div className="settings-subsection">
                        <div className="subsection-head">
                          <h3 className="subsection-title">服务器管理</h3>
                          {status.devices.length > 0 ? (
                            <span className="section-count">{status.devices.length}</span>
                          ) : null}
                        </div>

                        <form className="device-form" onSubmit={(ev) => void handleAddDevice(ev)}>
                          <input
                            type="text"
                            className="m3-input"
                            value={newDeviceName}
                            onChange={(ev) => setNewDeviceName(ev.target.value)}
                            placeholder="名称"
                            aria-label="服务器名称"
                            autoComplete="off"
                            disabled={busy || !canMutateDesktop}
                          />
                          <input
                            type="text"
                            className="m3-input m3-input-mono"
                            value={newDeviceEndpoint}
                            onChange={(ev) => setNewDeviceEndpoint(ev.target.value)}
                            placeholder="wss://..."
                            aria-label="服务器地址"
                            autoComplete="off"
                            spellCheck={false}
                            disabled={busy || !canMutateDesktop}
                          />
                          <button
                            type="submit"
                            className="btn btn-filled"
                            disabled={
                              busy ||
                              !canMutateDesktop ||
                              !newDeviceName.trim() ||
                              !newDeviceEndpoint.trim()
                            }
                          >
                            <Plus size={16} />
                            <span>保存</span>
                          </button>
                        </form>

                        {!showDefaultServiceRow && status.devices.length === 0 ? (
                          <div className="empty-state is-compact">
                            <Server size={20} />
                            <span>暂无已保存服务器</span>
                          </div>
                        ) : (
                          <ul className="device-list">
                            {showDefaultServiceRow ? (
                              <li
                                className={
                                  activePublicServer === status.defaultServer.trim()
                                    ? 'device-row is-active'
                                    : 'device-row'
                                }
                              >
                                <button
                                  type="button"
                                  className="device-select"
                                  onClick={() => {
                                    setExplicitServer('');
                                    setNetworkMode('public');
                                    setActionError('');
                                  }}
                                >
                                  <span className="device-name">
                                    {isPrivateServiceAlias(status.defaultServer)
                                      ? '专属公网服务'
                                      : '默认服务'}
                                  </span>
                                  <span className="device-url">
                                    {isPrivateServiceAlias(status.defaultServer)
                                      ? '公网'
                                      : maskServerUrl(status.defaultServer)}
                                  </span>
                                </button>
                              </li>
                            ) : null}
                            {status.devices.map((dev) => {
                              const active = activePublicServer === dev.endpoint.trim();
                              const isConfirming = confirmDeleteKey === `server:${dev.name}`;
                              return (
                                <li
                                  key={`${dev.name}:${dev.endpoint}`}
                                  className={active ? 'device-row is-active' : 'device-row'}
                                >
                                  <button
                                    type="button"
                                    className="device-select"
                                    onClick={() => handleSelectDevice(dev)}
                                  >
                                    <span className="device-name">
                                      {formatDeviceDisplayName(dev.name)}
                                    </span>
                                    <span className="device-url">{maskServerUrl(dev.endpoint)}</span>
                                  </button>
                                  <div className="row-actions">
                                    {isConfirming ? (
                                      <>
                                        <button
                                          type="button"
                                          className="btn btn-text-sm"
                                          disabled={busy}
                                          onClick={() => setConfirmDeleteKey('')}
                                        >
                                          取消
                                        </button>
                                        <button
                                          type="button"
                                          className="btn btn-danger btn-xs"
                                          disabled={busy || !canMutateDesktop}
                                          onClick={() => void handleRemoveDevice(dev)}
                                        >
                                          删除
                                        </button>
                                      </>
                                    ) : (
                                      <button
                                        type="button"
                                        className="icon-btn-sm is-danger"
                                        disabled={busy || !canMutateDesktop}
                                        aria-label={`删除 ${formatDeviceDisplayName(dev.name)}`}
                                        onClick={() => startConfirmDelete(`server:${dev.name}`)}
                                      >
                                        <Trash2 size={16} />
                                      </button>
                                    )}
                                  </div>
                                </li>
                              );
                            })}
                          </ul>
                        )}
                      </div>
                    </section>
                    <section className="panel-card settings-list">
                      <div className="setting-row">
                        <span className="setting-label">使用本机设备身份</span>
                        <Switch
                          checked={effectiveIdentity}
                          disabled={busy}
                          ariaLabel="使用本机设备身份"
                          onChange={(identity) => void handleToggleIdentity(identity)}
                        />
                      </div>
                      <div className="setting-row setting-row-stack">
                        <div className="setting-row-top">
                          <label htmlFor="directory-url-input" className="setting-label">
                            在线目录
                          </label>
                          <div className="directory-badges">
                            {activeDirectoryLabel ? (
                              <span className="service-mini-pill">{activeDirectoryLabel}</span>
                            ) : null}
                            <span className="presence-pill">
                              <span className={presenceDotClass} />
                              <span>{presenceLabel}</span>
                            </span>
                          </div>
                        </div>
                        <form
                          className="directory-form"
                          onSubmit={(ev) => void handleSaveDirectory(ev)}
                        >
                          <div className="directory-field">
                            <input
                              ref={directoryInputRef}
                              id="directory-url-input"
                              type="text"
                              className="directory-input"
                              value={directoryInput}
                              onChange={(ev) => {
                                setDirectoryInput(ev.target.value);
                                setDirectoryDirty(true);
                              }}
                              placeholder="wss://..."
                              autoComplete="off"
                              spellCheck={false}
                              disabled={busy || !canMutateDesktop}
                            />
                            {directoryInput ? (
                              <button
                                type="button"
                                className="icon-btn-sm"
                                aria-label="清空目录地址"
                                disabled={busy}
                                onClick={() => {
                                  setDirectoryInput('');
                                  setDirectoryDirty(true);
                                  directoryInputRef.current?.focus();
                                }}
                              >
                                <X size={15} />
                              </button>
                            ) : null}
                          </div>
                          <button
                            type="submit"
                            className="btn btn-filled"
                            disabled={
                              busy ||
                              !canMutateDesktop ||
                              !effectiveIdentity ||
                              !directoryInput.trim()
                            }
                          >
                            保存
                          </button>
                          {canUseConfiguredDirectory ? (
                            <button
                              type="button"
                              className="btn btn-tonal-sm"
                              disabled={busy || !canMutateDesktop || !effectiveIdentity}
                              onClick={() => void handleUseConfiguredDirectory()}
                            >
                              使用公网服务
                            </button>
                          ) : null}
                          <button
                            type="button"
                            className="btn btn-tonal-sm"
                            disabled={
                              busy ||
                              !canMutateDesktop ||
                              (!status.directory && status.presence === 'off')
                            }
                            onClick={() => void handleDisableDirectory()}
                          >
                            停用
                          </button>
                        </form>
                      </div>
                    </section>
                    {status.deskAvailable ? (
                      <section className="panel-card advanced-card">
                        <button
                          type="button"
                          className="advanced-trigger"
                          aria-expanded={advancedNetworkOpen}
                          aria-controls="network-advanced-panel"
                          onClick={() => setAdvancedNetworkOpen((open) => !open)}
                        >
                          <span className="subsection-title">高级</span>
                          {advancedNetworkOpen ? (
                            <ChevronUp size={16} />
                          ) : (
                            <ChevronDown size={16} />
                          )}
                        </button>
                        {advancedNetworkOpen ? (
                          <div id="network-advanced-panel" className="advanced-body">
                            <div className="setting-row">
                              <span className="setting-label">兼容旧版共享码</span>
                              <button
                                type="button"
                                className="btn btn-tonal-sm"
                                disabled={
                                  !canMutateDesktop ||
                                  busy ||
                                  isSessionActive ||
                                  startingShare ||
                                  (networkMode === 'public' &&
                                    (!activePublicServer || !isValidWssUrl(activePublicServer)))
                                }
                                onClick={() => void handleShare(true)}
                              >
                                生成共享码
                              </button>
                            </div>
                          </div>
                        ) : null}
                      </section>
                    ) : null}
                  </>
                )}
                {page === 'media' && (
                  <section className="panel-card settings-list">
                    <div className="setting-row">
                      <span className="setting-label">画质</span>
                      <Segmented
                        value={prefs.quality}
                        options={QUALITY_OPTIONS}
                        ariaLabel="画质"
                        onChange={(quality) => updatePrefs({ quality })}
                      />
                    </div>
                    <div className="setting-row">
                      <span className="setting-label">硬件加速</span>
                      <Switch
                        checked={prefs.hardware}
                        ariaLabel="硬件加速"
                        onChange={(hardware) => updatePrefs({ hardware })}
                      />
                    </div>
                    <div className="setting-row">
                      <span className="setting-label">像素对齐</span>
                      <Switch
                        checked={prefs.pixelPerfect}
                        ariaLabel="像素对齐"
                        onChange={(pixelPerfect) => updatePrefs({ pixelPerfect })}
                      />
                    </div>
                    <div className="setting-row">
                      <span className="setting-label">跨设备同步剪贴板</span>
                      <Switch
                        checked={prefs.clipboard}
                        ariaLabel="跨设备同步剪贴板"
                        onChange={(clipboard) => updatePrefs({ clipboard })}
                      />
                    </div>
                  </section>
                )}
                {page === 'access' && (
                  <section className="panel-card settings-list">
                    {status.peers.length === 0 && <div className="empty-state is-compact">暂无已记住设备</div>}
                    {status.peers.map((peer) => {
                      const online = isPeerOnline(peer);
                      const selectClass =
                        peer.access === 'control'
                          ? 'm3-select is-control'
                          : peer.access === 'view'
                            ? 'm3-select is-view'
                            : 'm3-select';
                      return (
                        <PeerPreferences
                          key={peer.id}
                          name={peer.name}
                          access={
                            <label className="access-select-wrap">
                              <span className="access-label">访问本机</span>
                              <span className="select-box">
                                <select
                                  className={selectClass}
                                  value={peer.access}
                                  disabled={busy || !canMutateDesktop}
                                  aria-label={`${peer.name} 访问本机权限`}
                                  onChange={(ev) =>
                                    handlePeerAccessSelect(
                                      peer,
                                      ev.target.value,
                                      ev.currentTarget,
                                    )
                                  }
                                >
                                  {ACCESS_OPTIONS.map((opt) => (
                                    <option key={opt.value} value={opt.value}>
                                      {opt.label}
                                    </option>
                                  ))}
                                </select>
                                <ChevronDown
                                  size={13}
                                  className="select-chevron"
                                  aria-hidden="true"
                                />
                              </span>
                            </label>
                          }
                          wake={
                            <WakeButton
                              peer={peer}
                              initiallyOpen={wakeTarget === peer.id}
                              peers={status.peers}
                              online={online}
                              disabled={busy || !canMutateDesktop || isSessionActive}
                            />
                          }
                        />
                      );
                    })}
                  </section>
                )}
                {page === 'session' && sessionToolsAvailable && <SessionTools />}
              </SettingsFrame>
            ) : null}
          </div>
        </main>
      </div>

      {showApprovalModal ? (
        <ApprovalDialog
          peer={status.peer}
          peerId={status.peerId}
          savedPeerName={approvalSavedPeer ? approvalSavedPeer.name : ''}
          viewOnly={status.viewOnly}
          approvalId={status.approvalId}
          remainingSecs={status.approvalRemainingSecs}
          checkCode={status.checkCode}
          clipboardRequested={status.clipboardRequested}
          allowControl={approvalControl}
          allowClipboard={approvalClipboard}
          onToggleControl={(control) =>
            setApprovalDraft({
              id: activeApprovalId,
              control,
              clipboard: approvalClipboard,
            })
          }
          onToggleClipboard={(clipboard) =>
            setApprovalDraft({
              id: activeApprovalId,
              control: approvalControl,
              clipboard,
            })
          }
          onApprove={() => void handleApprove()}
          onReject={() => void handleStop()}
          busy={busy}
          stale={statusStale}
          error={approvalError}
        />
      ) : null}

      {showAccessConfirmModal && pendingAccess ? (
        <AccessConfirmDialog
          peerId={pendingAccess.peerId}
          peerName={pendingAccess.peerName}
          currentAccess={pendingAccess.currentAccess}
          targetAccess={pendingAccess.targetAccess}
          busy={busy}
          stale={statusStale || !hasStatus}
          error={accessConfirmError}
          onConfirm={() => void handleConfirmPeerAccess()}
          onCancel={handleCancelAccessConfirm}
          onRevertToAsk={() => void handleRevertPeerAccess(pendingAccess.peerId, true)}
        />
      ) : null}
    </>
  );
}
