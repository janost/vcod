// What the script functions a mod calls answer with on mp_toujane (cod2-gsc-diff.md 5.2.3): anim
// lengths and root deltas, model parts, gametypes, aliases, brush model middles. A number prints as
// its whole part and what is left of it, for more digits than `%g` gives. No client joins.
//   PROBE_UNTIL='PROBE done' COD2_HOME=<abs path, no +> \
//   tools/run_probe_cod2_gsc.sh crates/cod2/tests/fixtures/builtins/probe_builtins.gsc
#using_animtree("multiplayer");
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::nothing;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
}

f(x)
{
	i = int(x);
	return "" + i + "+" + (x - i);
}

v(x)
{
	return f(x[0]) + "," + f(x[1]) + "," + f(x[2]);
}

p(name, x)
{
	logPrint("PROBE " + name + " " + x + "\n");
}

clip(name, a)
{
	p(name + " length", f(getAnimLength(a)));
	p(name + " move", v(getMoveDelta(a)));
	p(name + " move.25", v(getMoveDelta(a, 0.25)));
	p(name + " move.25-.7", v(getMoveDelta(a, 0.25, 0.7)));
	p(name + " move.8-.3", v(getMoveDelta(a, 0.8, 0.3)));
	p(name + " yaw", f(getAngleDelta(a)));
	p(name + " yaw.25", f(getAngleDelta(a, 0.25)));
	p(name + " yaw.25-.7", f(getAngleDelta(a, 0.25, 0.7)));
	p(name + " yaw.8-.3", f(getAngleDelta(a, 0.8, 0.3)));
	p(name + " end", animHasNotetrack(a, "end") + " End " + animHasNotetrack(a, "End") + " none " + animHasNotetrack(a, "nosuch"));
}

startGameType()
{
	precacheModel("xmodel/vehicle_opel_blitz_desert");
	clip("pb_walk_forward", %pb_walk_forward);
	clip("pb_prone_crawl_left", %pb_prone_crawl_left);
	clip("pb_stand_death_lowertorso", %pb_stand_death_lowertorso);
	clip("pl_crouchturn_90right", %pl_crouchturn_90right);
	clip("pl_crouchturn_90left", %pl_crouchturn_90left);
	clip("pb_prone_aim_grenade", %pb_prone_aim_grenade);
	clip("pt_stand_shoot", %pt_stand_shoot);
	p("branch", v(getMoveDelta(%torso)) + " " + getAngleDelta(%torso));
	p("north", f(getNorthYaw()));
	m = [];
	m[m.size] = "xmodel/vehicle_opel_blitz_desert";
	m[m.size] = "xmodel/weapon_mp40";
	m[m.size] = "xmodel/nosuch";
	m[m.size] = "XMODEL/Weapon_MP40";
	for (k = 0; k < m.size; k++)
	{
		n = getNumParts(m[k]);
		s = "";
		if (n < 2)
		{
			p("parts " + m[k], n);
			continue;
		}
		for (i = 0; i < n && i < 12; i++)
			s += getPartName(m[k], i) + " ";
		p("parts " + m[k], n + " " + s + getPartName(m[k], n - 1));
	}
	p("gametypes", isValidGameType("dm") + " " + isValidGameType("DM") + " " + isValidGameType("nosuch") + " " + isValidGameType("_teams") + " " + isValidGameType("") + " " + isDefined(isValidGameType()));
	a = [];
	a[a.size] = "MP_bomb_plant";
	a[a.size] = "mp_bomb_plant";
	a[a.size] = "nosuch";
	a[a.size] = "weap_mp40_fire";
	a[a.size] = "weap_mp40_fire_npc";
	a[a.size] = "ambient_mp_carentan_ext";
	a[a.size] = "ambient_france";
	a[a.size] = "ambient_africa";
	a[a.size] = "weap_bren_fire";
	a[a.size] = "";
	s = "";
	for (k = 0; k < a.size; k++)
		s += a[k] + "=" + soundExists(a[k]) + " ";
	p("sounds", s);
	c = getentarray("script_brushmodel", "classname");
	p("bmodels", c.size);
	for (k = 0; k < c.size && k < 4; k++)
		p("center", v(getBrushModelCenter(c[k])) + " at " + c[k].origin);
	o = spawn("script_origin", (10.3, 20.7, 30.1));
	p("origin", v(getBrushModelCenter(o)));
	o = spawn("script_model", (10.3, 20.7, 30.1));
	p("model0", v(getBrushModelCenter(o)));
	o setModel("xmodel/vehicle_opel_blitz_desert");
	p("model", v(getBrushModelCenter(o)));
	p("done", 1);
}
