// vcod's script radiusDamage probe for mp_crash (docs/research/cod4-combat.md
// 10.10.1), run by tools/run_probe_cod4_gsc.sh: no client, everything in the
// open air over the map's middle. A sedan script model `car` (not open to
// damage at first) and model-less script models open to damage around it;
// each phase sets off one `radiusDamage` and logs every `damage` notify in
// the order it came:
//   line    the blast 120 off the car's side; `behind` past the car on that
//           line, `aside` as far off the other way
//   car     the car open to damage too, the same blast
//   method  `car radiusDamage(...)`: the car is the inflictor and ignored
//   args    the attacker, means of death and weapon passed
//   order   three targets spawned in turn, then the first moved, a blast each
main()
{
	precacheModel( "vehicle_80s_sedan1_red_destructible_mp" );
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::cb;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread run();
}

cb() {}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}

target( name, at )
{
	t = spawn( "script_model", at );
	t.name = name;
	t setCanDamage( true );
	t.health = 100000;
	t thread watch();
	return t;
}

watch()
{
	self endon( "death" );
	for ( ;; )
	{
		self waittill( "damage", damage, attacker, dir, point, type, modelName, tagName, partName, iDFlags );
		who = "undefined";
		if ( isDefined( attacker ) )
			who = attacker.classname;
		logPrint( "PROBE radius damage " + level.phase + " " + self.name + " " + damage + " " + who + " " + type + " " + vecStr( point ) + " dir " + vecStr( dir ) + " names " + modelName + "|" + tagName + "|" + partName + " flags " + iDFlags + "\n" );
	}
}

phase( name )
{
	level.phase = name;
	logPrint( "PROBE radius phase " + name + "\n" );
}

run()
{
	wait 0.05;
	mid = ( 429, 126, 1500 );
	car = spawn( "script_model", mid );
	car setModel( "vehicle_80s_sedan1_red_destructible_mp" );
	car.name = "car";
	blast = mid + ( 0, -120, 30 );
	behind = target( "behind", mid + ( 0, 120, 30 ) );
	aside = target( "aside", mid + ( 0, -360, 30 ) );
	wait 0.05;
	logPrint( "PROBE radius trace " + bulletTracePassed( blast, behind.origin, false, undefined ) + " " + bulletTracePassed( blast, aside.origin, false, undefined ) + "\n" );

	phase( "line" );
	radiusDamage( blast, 300, 200, 50 );
	wait 0.05;

	phase( "car" );
	car setCanDamage( true );
	car.health = 100000;
	car thread watch();
	radiusDamage( blast, 300, 200, 50 );
	wait 0.05;

	phase( "method" );
	car radiusDamage( blast, 300, 200, 50 );
	wait 0.05;

	phase( "args" );
	radiusDamage( blast, 300, 200, 50, aside, "MOD_GRENADE_SPLASH", "frag_grenade_mp" );
	wait 0.05;

	car delete();
	behind delete();
	aside delete();
	wait 0.05;

	phase( "order" );
	o1 = target( "o1", mid + ( 100, 0, 0 ) );
	o2 = target( "o2", mid + ( -100, 0, 0 ) );
	o3 = target( "o3", mid + ( 0, 100, 0 ) );
	wait 0.05;
	radiusDamage( mid, 300, 200, 50 );
	wait 0.05;

	phase( "moved" );
	o1.origin = mid + ( 0, -100, 0 );
	wait 0.05;
	radiusDamage( mid, 300, 200, 50 );
	wait 0.05;
	logPrint( "PROBE radius done\n" );
}
