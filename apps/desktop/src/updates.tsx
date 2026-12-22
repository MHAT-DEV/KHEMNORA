import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { api } from "./api";
import type { ReleaseInfo, UpdateChannel, UpdateCheck } from "./types";

export const UPDATE_CHANNEL_KEY = "khemnora.update.channel";
export const UPDATE_AUTO_KEY = "khemnora.update.auto";
export const UPDATE_LAST_CHECK_KEY = "khemnora.update.lastCheck";
export const AUTO_CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;

interface UpdateContextValue {
  channel: UpdateChannel;
  setChannel: (channel: UpdateChannel) => void;
  autoCheck: boolean;
  setAutoCheck: (enabled: boolean) => void;
  available: ReleaseInfo | null;
  checking: boolean;
  error: string | null;
  lastChecked: number | null;
  /** Full result, including cached/stale metadata when GitHub is unreachable. */
  result: UpdateCheck | null;
  check: (manual?: boolean) => Promise<void>;
}

const UpdateContext = createContext<UpdateContextValue | null>(null);

function readChannel(): UpdateChannel {
  try {
    return window.localStorage.getItem(UPDATE_CHANNEL_KEY) === "beta"
      ? "beta"
      : "stable";
  } catch {
    return "stable";
  }
}

function readAutoCheck(): boolean {
  try {
    return window.localStorage.getItem(UPDATE_AUTO_KEY) !== "false";
  } catch {
    return true;
  }
}

function readLastCheck(): number | null {
  try {
    const raw = window.localStorage.getItem(UPDATE_LAST_CHECK_KEY);
    const value = raw ? Number(raw) : Number.NaN;
    return Number.isFinite(value) ? value : null;
  } catch {
    return null;
  }
}

const fallback: UpdateContextValue = {
  channel: "stable",
  setChannel: () => {},
  autoCheck: true,
  setAutoCheck: () => {},
  available: null,
  checking: false,
  error: null,
  lastChecked: null,
  result: null,
  check: async () => {},
};

export function UpdateProvider({ children }: { children: ReactNode }) {
  const [channel, setChannelState] = useState<UpdateChannel>(readChannel);
  const [autoCheck, setAutoCheckState] = useState<boolean>(readAutoCheck);
  const [available, setAvailable] = useState<ReleaseInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lastChecked, setLastChecked] = useState<number | null>(readLastCheck);
  const [result, setResult] = useState<UpdateCheck | null>(null);
  const checkingRef = useRef(false);

  const setChannel = useCallback((next: UpdateChannel) => {
    setChannelState(next);
    setAvailable(null);
    setError(null);
    setResult(null);
    setLastChecked(null);
    try {
      window.localStorage.setItem(UPDATE_CHANNEL_KEY, next);
      window.localStorage.removeItem(UPDATE_LAST_CHECK_KEY);
    } catch {
      // Applies for this session.
    }
  }, []);

  const setAutoCheck = useCallback((enabled: boolean) => {
    setAutoCheckState(enabled);
    try {
      window.localStorage.setItem(UPDATE_AUTO_KEY, String(enabled));
    } catch {
      // Applies for this session.
    }
  }, []);

  const check = useCallback(
    async (_manual = false) => {
      if (checkingRef.current) return;
      checkingRef.current = true;
      setChecking(true);
      setError(null);
      try {
        const checked = await api.checkUpdate(channel);
        setResult(checked);
        setAvailable(checked.available);
        // A cached answer carries the reason the live check failed.
        setError(checked.warning);
        const now = Date.now();
        setLastChecked(now);
        try {
          window.localStorage.setItem(UPDATE_LAST_CHECK_KEY, String(now));
        } catch {
          // Timestamp is only used to throttle automatic checks.
        }
      } catch (checkError) {
        // The Settings card shows this inline; no dialog is raised.
        setError(String(checkError));
      } finally {
        checkingRef.current = false;
        setChecking(false);
      }
    },
    [channel],
  );

  // One automatic check per interval, on startup.
  useEffect(() => {
    if (!autoCheck) return;
    const last = readLastCheck();
    if (last && Date.now() - last < AUTO_CHECK_INTERVAL_MS) return;
    void check(false);
    // Run once for this mount; manual checks use the current channel.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const value = useMemo(
    () => ({
      channel,
      setChannel,
      autoCheck,
      setAutoCheck,
      available,
      checking,
      error,
      lastChecked,
      result,
      check,
    }),
    [
      channel,
      setChannel,
      autoCheck,
      setAutoCheck,
      available,
      checking,
      error,
      lastChecked,
      result,
      check,
    ],
  );

  return <UpdateContext.Provider value={value}>{children}</UpdateContext.Provider>;
}

export function useUpdates(): UpdateContextValue {
  return useContext(UpdateContext) ?? fallback;
}
