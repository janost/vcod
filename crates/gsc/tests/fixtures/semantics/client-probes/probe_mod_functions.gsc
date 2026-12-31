// What the functions of the game module that no stock script calls answer on a server without a
// client (cod11-gsc-object-model.md 23.10). A number goes out twice: as %g prints it, and what is
// left past its thousandths times a million, which shows the bits %g rounds off.
#using_animtree("multiplayer");

main()
{
	level.callbackStartGameType = ::run;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

rest(f)
{
	whole = (int)(f * 1000);
	return (f - whole / 1000.0) * 1000000;
}

num(name, f)
{
	logPrint("PROBE " + name + " " + f + " | " + rest(f) + "\n");
}

vec(name, v)
{
	logPrint("PROBE " + name + " " + v[0] + " " + v[1] + " " + v[2] + " | " + rest(v[0]) + " "
		+ rest(v[1]) + " " + rest(v[2]) + "\n");
}

anims(name, a)
{
	num(name + " length", getAnimLength(a));
	vec(name + " move", getMoveDelta(a));
	vec(name + " move 0.5", getMoveDelta(a, 0.5));
	vec(name + " move 0.13 0.77", getMoveDelta(a, 0.13, 0.77));
	vec(name + " move 0.9 0.2", getMoveDelta(a, 0.9, 0.2));
	num(name + " turn", getAngleDelta(a));
	num(name + " turn 0.5", getAngleDelta(a, 0.5));
	num(name + " turn 0.13 0.77", getAngleDelta(a, 0.13, 0.77));
	num(name + " turn 0.9 0.2", getAngleDelta(a, 0.9, 0.2));
	logPrint("PROBE " + name + " notes " + animHasNotetrack(a, "end") + animHasNotetrack(a, "End")
		+ animHasNotetrack(a, "nosuch") + "\n");
}

weapon(name)
{
	class = getWeaponClassName(name);
	if (!isDefined(class))
		class = "undefined";
	logPrint("PROBE weapon " + name + " [" + getWeaponModel(name) + "] [" + class + "]\n");
}

health(name, e)
{
	was = e getNormalHealth();
	e setNormalHealth(0.5);
	half = e getNormalHealth();
	e setNormalHealth(7);
	over = e getNormalHealth();
	e setNormalHealth(0.001);
	logPrint("PROBE health " + name + " " + was + " " + half + " " + over + " "
		+ e getNormalHealth() + "\n");
}

run()
{
	wait 1;
	weapon("m1garand_mp");
	weapon("M1GARAND_MP");
	weapon("thompson_mp");
	weapon("thompson_semi_mp");
	weapon("bar_slow_mp");
	weapon("fraggrenade_mp");
	weapon("mg42_bipod_stand_mp");
	weapon("none");
	weapon("");
	weapon("nosuch_mp");

	model = "xmodel/playerbody_american_airborne";
	logPrint("PROBE parts " + getNumParts(model) + " " + getPartName(model, 0) + " "
		+ getPartName(model, 7) + " " + getPartName(model, getNumParts(model) - 1) + "\n");

	door = spawn("func_door", (0, 0, 0));
	rot = spawn("func_door_rotating", (0, 0, 0));
	org = spawn("script_origin", (0, 0, 0));
	was = "" + door isDoorLocked() + rot isDoorLocked() + org isDoorLocked();
	door lockDoor();
	rot lockDoor();
	org lockDoor();
	on = "" + door isDoorLocked() + rot isDoorLocked() + org isDoorLocked();
	door unlockDoor();
	rot unlockDoor();
	org unlockDoor();
	logPrint("PROBE doors " + was + " " + on + " " + door isDoorLocked() + rot isDoorLocked()
		+ org isDoorLocked() + "\n");
	org enableGrenadeBounce();

	health("origin", org);
	org.health = 200;
	health("max200", org);
	org.health = 0;
	logPrint("PROBE health zero " + org getNormalHealth() + "\n");

	vec("center origin", getBrushModelCenter(org));
	org.origin = (10.3, 20.7, 30.1);
	vec("center moved", getBrushModelCenter(org));
	list = getEntArray("script_brushmodel", "classname");
	for (i = 0; i < list.size && i < 6; i++)
		vec("center brush " + i, getBrushModelCenter(list[i]));
	if (list.size)
	{
		list[0].origin = (10.3, 20.7, 30.1);
		vec("center brush moved", getBrushModelCenter(list[0]));
	}
	list = getEntArray("trigger_hurt", "classname");
	for (i = 0; i < list.size && i < 3; i++)
		vec("center trigger " + i, getBrushModelCenter(list[i]));

	ambientStop();
	ambientStop(2.5);

	anims("pb_prone_crawl_left", %pb_prone_crawl_left);
	anims("pb_crouchrun_death_drop", %pb_crouchrun_death_drop);
	anims("pb_stand_death_lowertorso", %pb_stand_death_lowertorso);
	anims("pb_standjump_takeoff", %pb_standjump_takeoff);
	anims("pb_prone_aim_grenade", %pb_prone_aim_grenade);
	anims("pb_proneMG42gunner_fire_40left_level", %pb_proneMG42gunner_fire_40left_level);
	anims("pt_reload_stand_rifle", %pt_reload_stand_rifle);
	vec("legs move", getMoveDelta(%legs));
	num("legs turn", getAngleDelta(%legs, 0.2, 0.4));
	logPrint("PROBE done\n");
}
