//	Which names a script may spell in another case: events, in each of the statements that take one
//	and from the engine, struct and entity fields, functions, locals and array keys.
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
	level thread waits("lit", "First");
	level thread waits("lower", "first");
	level thread waits("built", "Fi" + "rst");
	level thread waits_literal();
	level thread ends_on("same", "First");
	level thread ends_on("lower", "first");
	level thread ends_on_literal();
	level thread matches("same", "First", "Value");
	level thread matches("event", "first", "Value");
	level thread matches("value", "First", "value");
	wait 0.05;
	logPrint("PROBE notify_first\n");
	level notify("First", "Value");
	wait 0.05;
	logPrint("PROBE notify_built\n");
	level thread waits("after_built", "Third");
	wait 0.05;
	level notify("Th" + "ird");
	wait 0.05;

	ent = spawn("script_origin", (0, 0, 0));
	ent thread waits("ent", "Second");
	ent thread waits("ent_lower", "second");
	ent thread ends_on("ent_lower", "second");
	wait 0.05;
	ent notify("Second");
	wait 0.05;

	// The mixed spelling first: an engine that looks its event up by folded name finds that one.
	ent thread waits("engine_mixed", "MoveDone");
	ent thread waits("engine", "movedone");
	ent thread ends_on("engine_mixed", "MoveDone");
	ent thread ends_on("engine", "movedone");
	ent moveTo((0, 0, 8), 0.1);
	wait 0.5;

	level.SomeField = 1;
	logPrint("PROBE struct_field " + isDefined(level.somefield) + "\n");
	ent.ScriptField = 1;
	logPrint("PROBE entity_script_field " + isDefined(ent.scriptfield) + "\n");
	ent.TargetName = "Mixed";
	logPrint("PROBE entity_engine_field " + isDefined(ent.targetname) + "\n");
	logPrint("PROBE entity_engine_value " + ent.targetname + "\n");
	SomeLocal = 1;
	logPrint("PROBE local " + isDefined(somelocal) + "\n");
	a = [];
	a["Key"] = 1;
	logPrint("PROBE array_key " + isDefined(a["key"]) + "\n");
	logPrint("PROBE string_value " + ("Key" == "key") + "\n");
	logPrint("PROBE function " + ANSWERS() + "\n");
	f = ::ANSWERS;
	logPrint("PROBE function_ref " + [[f]]() + "\n");
	logPrint("PROBE builtin " + ISDEFINED(a) + "\n");
	logPrint("PROBE name_case done\n");
}

answers()
{
	return 1;
}

waits(name, event)
{
	self waittill(event);
	logPrint("PROBE woke " + name + "\n");
}

waits_literal()
{
	self thread waits_lower_literal();
	self waittill("First");
	logPrint("PROBE woke literal\n");
}

waits_lower_literal()
{
	self waittill("first");
	logPrint("PROBE woke lower_literal\n");
}

ends_on(name, event)
{
	self endon(event);
	wait 0.2;
	logPrint("PROBE outlived " + name + "\n");
}

ends_on_literal()
{
	self endon("first");
	wait 0.2;
	logPrint("PROBE outlived literal\n");
}

matches(name, event, value)
{
	self waittillmatch(event, value);
	logPrint("PROBE matched " + name + "\n");
}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
