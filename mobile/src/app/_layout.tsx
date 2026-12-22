import { Stack } from "expo-router";
import { StatusBar } from "expo-status-bar";
import React from "react";
import { AuthProvider } from "@/lib/auth-context";

export default function RootLayout() {
  return (
    <AuthProvider>
      <StatusBar style="dark" />
      <Stack screenOptions={{ headerShown: false }}>
        <Stack.Screen name="index" />
        <Stack.Screen name="(auth)" />
        <Stack.Screen name="(tabs)" />
        <Stack.Screen name="leads/[id]/index" options={{ headerShown: true, title: "Lead Details" }} />
        <Stack.Screen name="leads/[id]/edit" options={{ headerShown: true, title: "Edit Lead" }} />
      </Stack>
    </AuthProvider>
  );
}
