//	What script sees of an entity, a hudelem and a player after delete(),
//	destroy() and kick() on CoD2 and CoD4: the handle, its fields, its own
//	threads, what waits on it, and what getEnt and getEntArray find.
//	Run by tools/run_probe_cod4_gsc.sh and tools/run_probe_cod2_gsc.sh at
//	developer 0; removed-captures.txt has both.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

say(what, v)
{
	if (!isdefined(v))
		v = "undefined";
	logPrint("PROBE rm_" + what + " " + v + "\n");
}

Callback_StartGameType()
{
	e = spawn("script_origin", (1, 2, 3));
	e.targetname = "rm_a";
	e.mark = "m";
	level.held = e;
	before = getentarray("script_origin", "classname");

	e thread self_sleeper();
	e thread self_level_waiter();
	e thread self_waiter();
	e thread self_death();
	e thread self_enddeath();
	e thread self_endstop();
	e thread self_caller();
	level thread level_death(e);
	level thread level_waiter(e);

	e delete();
	say("defined", isdefined(e));
	say("defined_copy", isdefined(level.held));
	say("equals_copy", e == level.held);
	say("mark", e.mark);
	say("origin", e.origin);
	say("targetname", e.targetname);
	say("classname", e.classname);
	say("getent", isdefined(getent("rm_a", "targetname")));
	now = getentarray("script_origin", "classname");
	say("array_less", before.size - now.size);
	e thread on_removed("thread");
	e on_removed("call");
	b = spawn("script_origin", (64, 0, 0));
	say("equals_new", e == b);
	say("main_line", 1);
	wait 0.05;
	say("frame_1", isdefined(e));
	e notify("rm_ping");
	wait 0.05;
	e notify("rm_stop");
	wait 0.2;
	level notify("rm_go");
	wait 0.5;
	say("later_mark", e.mark);
	say("later_defined", isdefined(e));

	h = newHudElem();
	h.mark = "h";
	h.x = 7;
	h thread hud_sleeper();
	h thread hud_death();
	h destroy();
	say("hud_defined", isdefined(h));
	say("hud_mark", h.mark);
	say("hud_x", h.x);
	h.mark = undefined;
	say("hud_mark_cleared", h.mark);
	h.x = undefined;
	say("hud_x_cleared", 1);
	h2 = newHudElem();
	say("hud_equals_new", h == h2);
	wait 0.3;

	g = newHudElem();
	g thread hud_frees_itself();
	f = spawn("script_origin", (0, 0, 0));
	f.mark = "f";
	f thread ent_frees_itself();
	wait 0.5;
	say("alive", isalive(e));
	say("player", isplayer(e));

	while (!isdefined(level.bot))
	{
		logPrint("bot wanted\n");
		addTestClient();
		wait 1;
	}
	wait 0.5;
	p = level.bot;
	p.mark = "p";
	p thread bot_sleeper();
	p thread bot_waiter();
	p thread bot_caller();
	wait 0.2;
	logPrint("kick\n");
	kick(p getEntityNumber());
	wait 0.2;
	say("bot_defined", isdefined(p));
	say("bot_mark", p.mark);
	wait 1.5;
	level notify("rm_bot_go");
	wait 0.1;

	b thread errors(e);
}

errors(e)
{
	e.mark = "m2";
	say("mark_written", e.mark);
	e.origin = (4, 5, 6);
	say("origin_written", e.origin);
	say("number", e getEntityNumber());
	e.list[0] = 1;
	say("list_written", isdefined(e.list));
	say("done", 1);
}

bot_sleeper()
{
	wait 1;
	say("bot_sleeper_woke", isdefined(self));
	say("bot_sleeper_mark", self.mark);
	say("bot_sleeper_state", self.sessionstate);
	wait 0.2;
	say("bot_sleeper_again", isdefined(self));
}

bot_waiter()
{
	level waittill("rm_bot_go");
	say("bot_waiter_woke", isdefined(self));
}

bot_caller()
{
	level sleep_on_level();
	say("bot_caller_returned", isdefined(self));
}

on_removed(how)
{
	say("on_removed_" + how, self.mark);
	wait 0.05;
	say("on_removed_" + how + "_woke", isdefined(self));
}

self_sleeper()
{
	wait 0.2;
	say("sleeper_woke", isdefined(self));
	say("sleeper_mark", self.mark);
	wait 0.6;
	say("sleeper_again", isdefined(self));
}

self_level_waiter()
{
	level waittill("rm_go");
	say("level_waiter_woke", isdefined(self));
}

self_waiter()
{
	self waittill("rm_ping");
	say("self_waiter_woke", isdefined(self));
	self waittill("rm_stop");
	say("self_waiter_again", isdefined(self));
}

self_death()
{
	self waittill("death", who);
	say("self_death_woke", isdefined(self));
	say("self_death_mark", self.mark);
	say("self_death_who", isdefined(who));
	wait 0.05;
	say("self_death_slept", isdefined(self));
}

self_enddeath()
{
	self endon("death");
	wait 0.1;
	say("enddeath_woke", 1);
}

self_endstop()
{
	self endon("rm_stop");
	wait 0.05;
	say("endstop_woke", isdefined(self));
	wait 0.2;
	say("endstop_past_stop", 1);
}

self_caller()
{
	level sleep_on_level();
	say("caller_returned", isdefined(self));
}

sleep_on_level()
{
	wait 0.1;
}

level_death(e)
{
	e waittill("death");
	say("level_death_woke", isdefined(e));
	say("level_death_origin", e.origin);
}

level_waiter(e)
{
	wait 0.05;
	e waittill("rm_stop");
	say("level_waiter_on_removed", isdefined(e));
}

hud_sleeper()
{
	wait 0.05;
	say("hud_sleeper_woke", isdefined(self));
}

hud_death()
{
	self waittill("death");
	say("hud_death_woke", isdefined(self));
}

hud_frees_itself()
{
	self hud_free();
	say("hud_free_returned", isdefined(self));
	wait 0.05;
	say("hud_free_slept", isdefined(self));
}

hud_free()
{
	self destroy();
	say("hud_free_inner", isdefined(self));
}

ent_frees_itself()
{
	self ent_free();
	say("ent_free_returned", self.mark);
	wait 0.05;
	say("ent_free_slept", self.mark);
}

ent_free()
{
	self delete();
	say("ent_free_inner", isdefined(self));
}

Callback_PlayerConnect()
{
	level.bot = self;
}

Callback_PlayerDisconnect()
{
	say("bot_callback", isdefined(self));
	self thread bot_late();
}

bot_late()
{
	wait 0.05;
	say("bot_late", isdefined(self));
}

Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, a, b) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, a, b) {}
