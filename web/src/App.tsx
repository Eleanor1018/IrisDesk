import { useCallback, useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import {
  AlertCircle,
  Check,
  ChevronDown,
  ClipboardPaste,
  Eye,
  EyeOff,
  Globe,
  Laptop,
  Monitor,
  Moon,
  Pencil,
  Plus,
  Radio,
  Server,
  Settings,
  ShieldCheck,
  Square,
  Sun,
  Trash2,
  Wifi,
  X,
} from 'lucide-react';
import {
  INITIAL_IDLE_STATUS,
  approveConnection,
  dialPeer,
  fetchStatus,
  findSavedPeerById,
  forgetDevice,
  forgetPeer,
  formatBackendError,
  formatShortPeerId,
  isDesktopRuntime,
  pinPeer,
  rememberDevice,
  renamePeer,
  setDirectory,
  setPeerAccess,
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
import { SessionPanel } from './components/SessionPanel';
import { IrisMark, Segmented, Switch } from './components/UiParts';
import {
  applyTheme,
  formatServerHost,
  isValidWssUrl,
  loadPreferences,
  pasteText,
  resolveTheme,
  savePreferences,
} from './lib/storage';
import type { Preferences, ThemeMode } from './lib/storage';

type TabKey = 'connect' | 'devices' | 'settings';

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
  const [prefs, setPrefs] = useState<Preferences>(() => loadPreferences());
  const [status, setStatus] = useState<Status>(INITIAL_IDLE_STATUS);
  const [hasStatus, setHasStatus] = useState(false);
  const [statusStale, setStatusStale] = useState(false);
  const [serverUrl, setServerUrl] = useState('');
  const [directoryInput, setDirectoryInput] = useState('');
  const [directoryDirty, setDirectoryDirty] = useState(false);
  const [viewerInvite, setViewerInvite] = useState('');
  const [viewerInviteShown, setViewerInviteShown] = useState(false);
  const [viewerClipboard, setViewerClipboard] = useState(false);
  const [selectedPeerId, setSelectedPeerId] = useState('');
  const [deviceMenuOpen, setDeviceMenuOpen] = useState(false);
  const [peerMenuOpen, setPeerMenuOpen] = useState(false);
  const [newDeviceName, setNewDeviceName] = useState('');
  const [newDeviceEndpoint, setNewDeviceEndpoint] = useState('');
  const [editingPeer, setEditingPeer] = useState<{ id: string; name: string } | null>(null);
  const [confirmDeleteKey, setConfirmDeleteKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState('');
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
  const inviteInputRef = useRef<HTMLInputElement | null>(null);
  const directoryInputRef = useRef<HTMLInputElement | null>(null);
  const pickerRef = useRef<HTMLDivElement | null>(null);
  const peerPickerRef = useRef<HTMLDivElement | null>(null);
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
    if (!deviceMenuOpen) return;
    const onPointerDown = (ev: MouseEvent) => {
      if (pickerRef.current && !pickerRef.current.contains(ev.target as Node)) {
        setDeviceMenuOpen(false);
      }
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') setDeviceMenuOpen(false);
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [deviceMenuOpen]);

  useEffect(() => {
    if (!peerMenuOpen) return;
    const onPointerDown = (ev: MouseEvent) => {
      if (peerPickerRef.current && !peerPickerRef.current.contains(ev.target as Node)) {
        setPeerMenuOpen(false);
      }
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') setPeerMenuOpen(false);
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [peerMenuOpen]);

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
        setDirectoryInput(status.directory);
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

  const handleStop = useCallback(async () => {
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
  }, [refreshStatus]);

  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'F12' && !ev.repeat && desktop && status.phase !== 'idle') {
        ev.preventDefault();
        void handleStop();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [desktop, handleStop, status.phase]);

  function validateServer(raw: string): string | null {
    const trimmed = raw.trim();
    if (!trimmed) return '';
    if (!isValidWssUrl(trimmed)) {
      setActionError('请输入有效的 wss:// 服务器地址。');
      return null;
    }
    return trimmed;
  }

  async function handleConnect(ev: FormEvent) {
    ev.preventDefault();
    let expectedPeer = '';
    if (selectedPeerId) {
      const matched = findSavedPeerById(status.peers, selectedPeerId);
      if (!matched) {
        setActionError('已选设备已移除。');
        return;
      }
      expectedPeer = matched.id;
    }
    const invite = viewerInvite.trim();
    if (!invite) {
      setActionError('请输入邀请码。');
      inviteInputRef.current?.focus();
      return;
    }
    const server = validateServer(serverUrl);
    if (server === null) return;
    setBusy(true);
    setActionError('');
    try {
      await startSession({
        role: 'viewer',
        invite,
        server,
        quality: prefs.quality,
        hardware: prefs.hardware,
        relay: Boolean(server) && prefs.relay,
        pixelPerfect: prefs.pixelPerfect,
        clipboard: viewerClipboard,
        identity: prefs.identity,
        expectedPeer,
      });
      setViewerInvite('');
      setViewerInviteShown(false);
      setViewerClipboard(false);
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err, invite));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleShare() {
    const server = validateServer(serverUrl);
    if (server === null) return;
    setBusy(true);
    setActionError('');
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
        identity: prefs.identity,
        expectedPeer: '',
      });
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handlePasteInvite() {
    setActionError('');
    const text = await pasteText();
    if (text === null) {
      setActionError('无法读取剪贴板，请直接粘贴。');
      inviteInputRef.current?.focus();
      return;
    }
    setViewerInvite(text.trim());
  }

  async function handleApprove() {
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
    setConfirmDeleteKey('');
    setActionError('');
    setEditingPeer({ id: peer.id, name: peer.name });
  }

  function startConfirmDelete(key: string) {
    setEditingPeer(null);
    setActionError('');
    setConfirmDeleteKey(key);
  }

  async function handleSubmitRenamePeer(ev: FormEvent, peer: SavedPeer) {
    ev.preventDefault();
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
    setBusy(true);
    setActionError('');
    try {
      await forgetPeer(peer.id);
      if (mountedRef.current) {
        setConfirmDeleteKey('');
        if (editingPeer?.id === peer.id) setEditingPeer(null);
        if (selectedPeerId === peer.id) {
          setSelectedPeerId('');
          setViewerInvite('');
          setViewerInviteShown(false);
          if (serverUrl.trim() === peer.endpoint.trim()) {
            setServerUrl('');
          }
        }
      }
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  function handleSelectPeer(peer: SavedPeer) {
    setSelectedPeerId(peer.id);
    setServerUrl(peer.endpoint);
    setPeerMenuOpen(false);
    setDeviceMenuOpen(false);
    setActionError('');
    setTab('connect');
    window.setTimeout(() => {
      inviteInputRef.current?.focus();
    }, 0);
  }

  async function handleAddDevice(ev: FormEvent) {
    ev.preventDefault();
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
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleRemoveDevice(name: string) {
    setBusy(true);
    setActionError('');
    try {
      await forgetDevice(name);
      if (mountedRef.current) setConfirmDeleteKey('');
      await refreshStatus(false);
    } catch (err) {
      setActionError(formatBackendError(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  function handleSelectDevice(device: SavedDevice) {
    setServerUrl(device.endpoint);
    setDeviceMenuOpen(false);
    setPeerMenuOpen(false);
    setActionError('');
    setTab('connect');
  }

  async function handleSaveDirectory(ev: FormEvent) {
    ev.preventDefault();
    if (!prefs.identity) {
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
      setDirectoryInput(persisted);
      setDirectoryDirty(false);
    } catch (err) {
      if (mountedRef.current) {
        setActionError(formatBackendError(err));
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  }

  async function handleDisableDirectory() {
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
      setDirectoryInput(persisted);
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
    if (!desktop || busy || !hasStatus || statusStale || isSessionActive) return;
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
        quality: prefs.quality,
        hardware: prefs.hardware,
        relay: prefs.relay,
        pixelPerfect: prefs.pixelPerfect,
      });
      if (!mountedRef.current) return;
      setViewerInvite('');
      setViewerInviteShown(false);
      setViewerClipboard(false);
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

  function toggleQuickTheme() {
    const current = resolveTheme(prefs.theme);
    updatePrefs({ theme: current === 'dark' ? 'light' : 'dark' });
  }

  const isSessionActive = status.phase !== 'idle' && status.phase !== 'error';
  const showApprovalModal = status.phase === 'approval' && status.role === 'host';
  const showAccessConfirmModal = Boolean(pendingAccess) && !showApprovalModal;
  const directoryOnline =
    hasStatus && !statusStale && Boolean(status.directory) && status.presence === 'online';
  const isPeerOnline = (peer: SavedPeer) => directoryOnline && peer.online;
  const canDialPeer = (peer: SavedPeer) =>
    desktop && !busy && !isSessionActive && isPeerOnline(peer);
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
  const activeSelectedPeer = findSavedPeerById(status.peers, selectedPeerId);
  const selectedPeerMissing = Boolean(selectedPeerId) && !activeSelectedPeer;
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
  const backendErrorText =
    status.phase === 'error' ? formatBackendError(status.message || '连接已中断。') : '';
  const bannerMessage = backendErrorText || actionError || pollError;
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
            {status.phase !== 'idle' ? (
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
                  disabled={busy}
                  aria-label={status.reconnecting ? '取消重连' : '停止会话'}
                  onClick={() => void handleStop()}
                >
                  <Square size={11} fill="currentColor" />
                </button>
              </div>
            ) : null}
            <button
              type="button"
              className="icon-btn"
              aria-label="切换外观"
              onClick={toggleQuickTheme}
            >
              {resolvedDark ? <Sun size={18} /> : <Moon size={18} />}
            </button>
          </div>
        </header>

        <main className="app-body">
          <div className="stage">
            {bannerMessage ? (
              <div className="error-banner" role="alert">
                <div className="error-banner-text">
                  <AlertCircle size={17} />
                  <span>{bannerMessage}</span>
                </div>
                {status.phase === 'error' ? (
                  <button
                    type="button"
                    className="btn btn-text-danger"
                    disabled={busy}
                    onClick={() => void handleStop()}
                  >
                    停止
                  </button>
                ) : (
                  <button
                    type="button"
                    className="icon-btn-sm"
                    aria-label="关闭提示"
                    onClick={() => {
                      setActionError('');
                      setPollError('');
                    }}
                  >
                    <X size={15} />
                  </button>
                )}
              </div>
            ) : null}

            {tab === 'connect' ? (
              isSessionActive ? (
                <SessionPanel
                  status={status}
                  busy={busy}
                  onStop={() => void handleStop()}
                  onCopyError={setActionError}
                  onPinPeer={handlePinPeer}
                />
              ) : (
                <div className="connect-stage">
                  {status.peers.length > 0 ? (
                    <section
                      className="panel-card my-devices-card"
                      aria-labelledby="my-devices-heading"
                    >
                      <div className="my-devices-head">
                        <div className="section-head-title">
                          <div className="icon-badge-sm is-primary">
                            <Laptop size={15} />
                          </div>
                          <h2 id="my-devices-heading" className="section-title">
                            我的设备
                          </h2>
                          <span className="section-count">{status.peers.length}</span>
                        </div>
                        <button
                          type="button"
                          className="presence-pill is-interactive"
                          onClick={() => setTab('settings')}
                        >
                          <span className={presenceDotClass} />
                          <span>{presenceLabel}</span>
                        </button>
                      </div>

                      <ul className="my-devices-grid">
                        {status.peers.map((peer) => {
                          const online = isPeerOnline(peer);
                          const dialable = canDialPeer(peer);
                          const selected = selectedPeerId === peer.id;
                          return (
                            <li
                              key={peer.id}
                              className={selected ? 'my-device-tile is-active' : 'my-device-tile'}
                            >
                              <button
                                type="button"
                                className="my-device-select"
                                onClick={() => handleSelectPeer(peer)}
                              >
                                <span
                                  className={online ? 'status-dot is-live' : 'status-dot is-off'}
                                  aria-hidden="true"
                                />
                                <span className="my-device-copy">
                                  <span className="my-device-name-row">
                                    <span className="device-name">{peer.name}</span>
                                    <span
                                      className={online ? 'peer-state is-online' : 'peer-state'}
                                    >
                                      {online ? '在线' : '离线'}
                                    </span>
                                  </span>
                                  <span className="peer-id-text" title={peer.id}>
                                    {formatShortPeerId(peer.id)}
                                  </span>
                                </span>
                              </button>
                              <button
                                type="button"
                                className={
                                  online ? 'btn btn-filled btn-xs' : 'btn btn-tonal-sm btn-xs'
                                }
                                disabled={!dialable}
                                aria-label={`连接 ${peer.name}`}
                                onClick={() => void handleDialPeer(peer)}
                              >
                                连接
                              </button>
                            </li>
                          );
                        })}
                      </ul>
                    </section>
                  ) : null}

                  <div className="server-bar" ref={pickerRef}>
                    <div className="server-leading">
                      {serverUrl.trim() ? <Globe size={17} /> : <Wifi size={17} />}
                      <label htmlFor="server-url-input" className="server-label">
                        服务器
                      </label>
                    </div>
                    <input
                      id="server-url-input"
                      type="text"
                      className="server-input"
                      value={serverUrl}
                      onChange={(ev) => setServerUrl(ev.target.value)}
                      placeholder="局域网 · wss://..."
                      autoComplete="off"
                      spellCheck={false}
                    />
                    {serverUrl ? (
                      <button
                        type="button"
                        className="icon-btn-sm"
                        aria-label="清空服务器"
                        onClick={() => setServerUrl('')}
                      >
                        <X size={15} />
                      </button>
                    ) : null}
                    {status.devices.length > 0 ? (
                      <button
                        type="button"
                        className="picker-btn"
                        aria-expanded={deviceMenuOpen}
                        onClick={() => {
                          setPeerMenuOpen(false);
                          setDeviceMenuOpen((open) => !open);
                        }}
                      >
                        <span>服务器</span>
                        <ChevronDown size={14} />
                      </button>
                    ) : null}
                    {deviceMenuOpen ? (
                      <div className="picker-menu" role="menu">
                        <button
                          type="button"
                          role="menuitem"
                          className={!serverUrl.trim() ? 'picker-item is-selected' : 'picker-item'}
                          onClick={() => {
                            setServerUrl('');
                            setDeviceMenuOpen(false);
                          }}
                        >
                          <span>局域网</span>
                          {!serverUrl.trim() ? <Check size={14} /> : null}
                        </button>
                        {status.devices.map((dev) => {
                          const selected = serverUrl.trim() === dev.endpoint;
                          return (
                            <button
                              key={`${dev.name}:${dev.endpoint}`}
                              type="button"
                              role="menuitem"
                              className={selected ? 'picker-item is-selected' : 'picker-item'}
                              onClick={() => handleSelectDevice(dev)}
                            >
                              <span className="picker-item-copy">
                                <strong>{dev.name}</strong>
                                <small>{dev.endpoint}</small>
                              </span>
                              {selected ? <Check size={14} /> : null}
                            </button>
                          );
                        })}
                      </div>
                    ) : null}
                  </div>

                  <div className="action-grid">
                    <form className="hero-card" onSubmit={(ev) => void handleConnect(ev)}>
                      <div className="card-head-split">
                        <div className="card-head">
                          <div className="icon-badge is-primary">
                            <Monitor size={20} />
                          </div>
                          <h1 className="card-title">远程连接</h1>
                        </div>
                        {status.peers.length > 0 ? (
                          <div className="peer-picker-wrap" ref={peerPickerRef}>
                            <button
                              type="button"
                              className="picker-btn"
                              aria-expanded={peerMenuOpen}
                              onClick={() => {
                                setDeviceMenuOpen(false);
                                setPeerMenuOpen((open) => !open);
                              }}
                            >
                              <span>设备</span>
                              <ChevronDown size={14} />
                            </button>
                            {peerMenuOpen ? (
                              <div className="picker-menu peer-picker-menu" role="menu">
                                {status.peers.map((peer) => {
                                  const selected = selectedPeerId === peer.id;
                                  const online = isPeerOnline(peer);
                                  return (
                                    <button
                                      key={peer.id}
                                      type="button"
                                      role="menuitem"
                                      className={
                                        selected ? 'picker-item is-selected' : 'picker-item'
                                      }
                                      onClick={() => handleSelectPeer(peer)}
                                    >
                                      <span className="picker-item-copy">
                                        <span className="picker-item-title">
                                          <span
                                            className={
                                              online ? 'status-dot is-live' : 'status-dot is-off'
                                            }
                                            aria-hidden="true"
                                          />
                                          <strong>{peer.name}</strong>
                                        </span>
                                        <small title={peer.id}>
                                          {formatShortPeerId(peer.id)} ·{' '}
                                          {formatServerHost(peer.endpoint)}
                                        </small>
                                      </span>
                                      {selected ? <Check size={14} /> : null}
                                    </button>
                                  );
                                })}
                              </div>
                            ) : null}
                          </div>
                        ) : null}
                      </div>

                      <div className="card-fields">
                        {activeSelectedPeer ? (
                          <div className="selected-peer-chip">
                            <div className="selected-peer-info">
                              <ShieldCheck size={15} />
                              <span className="selected-peer-name">{activeSelectedPeer.name}</span>
                              <code className="peer-id-chip" title={activeSelectedPeer.id}>
                                {formatShortPeerId(activeSelectedPeer.id)}
                              </code>
                            </div>
                            <button
                              type="button"
                              className="icon-btn-sm"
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

                        <label htmlFor="viewer-invite-input" className="field-caption">
                          邀请码
                        </label>
                        <div className="invite-field">
                          <input
                            ref={inviteInputRef}
                            id="viewer-invite-input"
                            type={viewerInviteShown ? 'text' : 'password'}
                            className="invite-input"
                            value={viewerInvite}
                            onChange={(ev) => setViewerInvite(ev.target.value)}
                            placeholder="输入邀请码"
                            autoComplete="off"
                            spellCheck={false}
                          />
                          <button
                            type="button"
                            className="icon-btn-sm"
                            aria-label={viewerInviteShown ? '隐藏邀请码' : '显示邀请码'}
                            onClick={() => setViewerInviteShown((shown) => !shown)}
                          >
                            {viewerInviteShown ? <EyeOff size={16} /> : <Eye size={16} />}
                          </button>
                          <button
                            type="button"
                            className="icon-btn-sm"
                            aria-label="粘贴邀请码"
                            onClick={() => void handlePasteInvite()}
                          >
                            <ClipboardPaste size={16} />
                          </button>
                        </div>

                        <div className="inline-toggle">
                          <span className="setting-label">请求剪贴板</span>
                          <Switch
                            checked={viewerClipboard}
                            onChange={setViewerClipboard}
                            disabled={busy}
                            ariaLabel="请求剪贴板"
                          />
                        </div>
                      </div>

                      <button
                        type="submit"
                        className="btn btn-filled btn-block"
                        disabled={busy || !viewerInvite.trim() || selectedPeerMissing}
                      >
                        连接
                      </button>
                    </form>

                    <section className="hero-card hero-card-share">
                      <div className="card-head">
                        <div className="icon-badge is-tertiary">
                          <Radio size={20} />
                        </div>
                        <h2 className="card-title">共享本机</h2>
                      </div>

                      <div className="share-visual">
                        <div className="share-halo">
                          <IrisMark size={44} />
                        </div>
                        <span className="target-pill">
                          {serverUrl.trim() ? <Globe size={13} /> : <Wifi size={13} />}
                          <span>{formatServerHost(serverUrl)}</span>
                        </span>
                      </div>

                      <button
                        type="button"
                        className="btn btn-tonal btn-block"
                        disabled={busy}
                        onClick={() => void handleShare()}
                      >
                        生成邀请码
                      </button>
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
                        onClick={() => setTab('settings')}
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
                        const selectClass =
                          peer.access === 'control'
                            ? 'm3-select is-control'
                            : peer.access === 'view'
                              ? 'm3-select is-view'
                              : 'm3-select';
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
                                  disabled={busy}
                                />
                                <button
                                  type="submit"
                                  className="icon-btn-sm is-confirm"
                                  disabled={busy || !editingPeer.name.trim()}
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
                                  <span
                                    className="peer-endpoint-pill"
                                    title={peer.endpoint.trim() || '局域网'}
                                  >
                                    {peer.endpoint.trim() ? (
                                      <Globe size={11} />
                                    ) : (
                                      <Wifi size={11} />
                                    )}
                                    <span>{formatServerHost(peer.endpoint)}</span>
                                  </span>
                                </button>
                                <div className="peer-row-controls">
                                  <label className="access-select-wrap">
                                    <span className="access-label">访问本机</span>
                                    <span className="select-box">
                                      <select
                                        className={selectClass}
                                        value={peer.access}
                                        disabled={busy}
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
                                          disabled={busy}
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
                                        <button
                                          type="button"
                                          className="icon-btn-sm"
                                          disabled={busy}
                                          aria-label={`重命名 ${peer.name}`}
                                          onClick={() => startRenamingPeer(peer)}
                                        >
                                          <Pencil size={15} />
                                        </button>
                                        <button
                                          type="button"
                                          className="icon-btn-sm is-danger"
                                          disabled={busy}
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

                <section className="panel-card" aria-labelledby="saved-servers-heading">
                  <div className="section-head">
                    <div className="section-head-title">
                      <div className="icon-badge-sm is-tertiary">
                        <Server size={16} />
                      </div>
                      <h2 id="saved-servers-heading" className="section-title">
                        服务器
                      </h2>
                    </div>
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
                    />
                    <button
                      type="submit"
                      className="btn btn-filled"
                      disabled={busy || !newDeviceName.trim() || !newDeviceEndpoint.trim()}
                    >
                      <Plus size={16} />
                      <span>保存</span>
                    </button>
                  </form>

                  {status.devices.length === 0 ? (
                    <div className="empty-state is-compact">
                      <Server size={22} />
                      <span>暂无服务器</span>
                    </div>
                  ) : (
                    <ul className="device-list">
                      {status.devices.map((dev) => {
                        const active = serverUrl.trim() === dev.endpoint;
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
                              <span className="device-name">{dev.name}</span>
                              <span className="device-url">{dev.endpoint}</span>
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
                                    disabled={busy}
                                    onClick={() => void handleRemoveDevice(dev.name)}
                                  >
                                    删除
                                  </button>
                                </>
                              ) : (
                                <button
                                  type="button"
                                  className="icon-btn-sm is-danger"
                                  disabled={busy}
                                  aria-label={`删除 ${dev.name}`}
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
                </section>
              </div>
            ) : null}

            {tab === 'settings' ? (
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
                  <span className="setting-label">强制中继</span>
                  <Switch
                    checked={prefs.relay}
                    ariaLabel="强制中继"
                    onChange={(relay) => updatePrefs({ relay })}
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
                  <span className="setting-label">使用本机设备身份</span>
                  <Switch
                    checked={prefs.identity}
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
                    <span className="presence-pill">
                      <span className={presenceDotClass} />
                      <span>{presenceLabel}</span>
                    </span>
                  </div>
                  <form className="directory-form" onSubmit={(ev) => void handleSaveDirectory(ev)}>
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
                        disabled={busy}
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
                      disabled={busy || !prefs.identity || !directoryInput.trim()}
                    >
                      保存
                    </button>
                    <button
                      type="button"
                      className="btn btn-tonal-sm"
                      disabled={
                        busy || (!status.directory && status.presence === 'off' && !statusStale)
                      }
                      onClick={() => void handleDisableDirectory()}
                    >
                      停用
                    </button>
                  </form>
                </div>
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
