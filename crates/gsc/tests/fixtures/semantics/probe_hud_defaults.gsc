//	What each field of a hudelem no script wrote reads, and what reset() leaves. A name the game's
//	table does not have is a script field, undefined.
//	Run by tools/run_probe.sh; every logPrint line is one measurement.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	h = newHudElem();
	fields(h);
	h.x = 11;
	h.y = 12;
	h.fontscale = 2;
	h.font = "bigfixed";
	h.alignx = "right";
	h.aligny = "bottom";
	h.color = (0, 1, 0);
	h.alpha = 0;
	h.sort = 5;
	h.archived = 0;
	h.label = &"PROBE_LABEL";
	h setTimer(5);
	h reset();
	logPrint("PROBE after reset\n");
	fields(h);
	logPrint("PROBE hud_defaults done\n");
}

fields(h)
{
	show("x", h.x);
	show("y", h.y);
	show("z", h.z);
	show("fontscale", h.fontscale);
	show("font", h.font);
	show("alignx", h.alignx);
	show("aligny", h.aligny);
	show("horzalign", h.horzalign);
	show("vertalign", h.vertalign);
	show("color", h.color);
	show("alpha", h.alpha);
	show("glowcolor", h.glowcolor);
	show("glowalpha", h.glowalpha);
	show("sort", h.sort);
	show("foreground", h.foreground);
	show("hidewhendead", h.hidewhendead);
	show("hidewheninmenu", h.hidewheninmenu);
	show("archived", h.archived);
	show("label", h.label);
}

show(name, value)
{
	if (isDefined(value))
		logPrint("PROBE " + name + " [" + value + "]\n");
	else
		logPrint("PROBE " + name + " undefined\n");
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
