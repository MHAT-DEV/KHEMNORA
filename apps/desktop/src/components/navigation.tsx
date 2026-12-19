import { createContext, useContext, type ReactNode } from "react";

export interface NavigationContextValue {
  activeId: string;
  navigate: (id: string) => void;
}

const noop = () => {};

const NavigationContext = createContext<NavigationContextValue | null>(null);

export function NavigationProvider({
  value,
  children,
}: {
  value: NavigationContextValue;
  children: ReactNode;
}) {
  return <NavigationContext.Provider value={value}>{children}</NavigationContext.Provider>;
}

export function useNavigation(): NavigationContextValue | null {
  return useContext(NavigationContext);
}

// Pages can live without the shell (tests, isolated previews): fall back to a
// no-op instead of throwing.
export function useNavigate(): (id: string) => void {
  const context = useContext(NavigationContext);
  return context ? context.navigate : noop;
}
