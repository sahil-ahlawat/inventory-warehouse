import { Tabs } from "expo-router";
import React from "react";
import { useAuth } from "@/lib/auth-context";
import { theme } from "@/lib/config";

export default function TabsLayout() {
  const { isAdminOrAbove } = useAuth();
  return (
    <Tabs
      screenOptions={{
        tabBarActiveTintColor: theme.primary,
        tabBarInactiveTintColor: theme.muted,
        headerShown: true,
      }}
    >
      <Tabs.Screen name="leads" options={{ title: "Leads" }} />
      <Tabs.Screen
        name="integrations"
        options={{ title: "Integrations", href: isAdminOrAbove ? undefined : null }}
      />
      <Tabs.Screen
        name="admin"
        options={{ title: "Admin", href: isAdminOrAbove ? undefined : null }}
      />
    </Tabs>
  );
}
