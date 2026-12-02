//	A thread whose own call frees its self: a hudelem thread that calls
//	`self destroy()`, then logs in the same function, from a callee, from
//	its callers and after a wait. probe_stale_self_hud is the free from
//	another thread while this one sleeps.
//	Run by tools/run_probe.sh; every logPrint line is one measurement.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

Callback_StartGameType()
{
	// The free in the thread's own function, a call after it.
	a = newHudElem();
	a thread direct();
	wait 0.2;
	// The free two calls down the thread.
	b = newHudElem();
	b thread outer();
	wait 0.2;
	// The free in a plain call on the hudelem from a thread on level.
	c = newHudElem();
	c free_self("plain");
	logPrint("PROBE self_free_plain_caller\n");
	wait 0.2;
	// The free in a call on level from a thread on the hudelem.
	d = newHudElem();
	d thread hud_calls_level();
	wait 0.2;
	// The free and a wait in a plain call on the hudelem from a thread on
	// level.
	e = newHudElem();
	level thread level_calls_sleeper(e);
	wait 0.2;
	// A thread on a hudelem asleep in a call on level while another thread
	// frees the hudelem.
	g = newHudElem();
	g thread base_on_hud();
	wait 0.05;
	g destroy();
	wait 0.3;
	// The entity case of the sleeper: delete() frees 100 ms later.
	s = spawn("script_origin", (0, 0, 0));
	level thread level_calls_ent_sleeper(s);
	wait 0.5;
	logPrint("PROBE self_free_done\n");
}

direct()
{
	self destroy();
	logPrint("PROBE self_free_direct_same_step " + isDefined(self) + "\n");
	callee_calls("direct");
	logPrint("PROBE self_free_direct_after_callee\n");
	wait 0.05;
	logPrint("PROBE self_free_direct_next_step\n");
}

callee_calls(tag)
{
	callee(tag);
	logPrint("PROBE self_free_" + tag + "_callee_returned\n");
}

callee(tag)
{
	logPrint("PROBE self_free_" + tag + "_callee\n");
}

outer()
{
	mid();
	logPrint("PROBE self_free_outer_returned\n");
	wait 0.05;
	logPrint("PROBE self_free_outer_next_step\n");
}

mid()
{
	free_self("inner");
	logPrint("PROBE self_free_mid_returned\n");
}

free_self(tag)
{
	self destroy();
	logPrint("PROBE self_free_" + tag + "_inner " + isDefined(self) + "\n");
}

hud_calls_level()
{
	level free_other(self);
	logPrint("PROBE self_free_hud_calls_level_returned\n");
	wait 0.05;
	logPrint("PROBE self_free_hud_calls_level_next_step\n");
}

level_calls_sleeper(h)
{
	h free_and_sleep();
	logPrint("PROBE self_free_sleeper_caller\n");
}

free_and_sleep()
{
	self destroy();
	wait 0.05;
	logPrint("PROBE self_free_sleeper_woke\n");
}

base_on_hud()
{
	level sleep_on_level();
	logPrint("PROBE self_free_base_returned\n");
}

sleep_on_level()
{
	wait 0.1;
	logPrint("PROBE self_free_level_frame_woke\n");
}

level_calls_ent_sleeper(s)
{
	s ent_sleeper();
	logPrint("PROBE self_free_ent_sleeper_caller\n");
}

ent_sleeper()
{
	self delete();
	wait 0.3;
	logPrint("PROBE self_free_ent_sleeper_woke\n");
}

free_other(h)
{
	h destroy();
	logPrint("PROBE self_free_level_callee " + isDefined(h) + "\n");
}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
