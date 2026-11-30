// vcod's bulletTrace pass probe for mp_crash (docs/research/cod4-collision.md
// 3.4.1.2), run by tools/run_probe_cod4_gsc.sh: two bomb objective script
// models in the open air over the map's middle, `a` and `b`, 200 units
// apart. Each row traces straight down through `a` passing an entity and
// logs whether the trace met `a`: passing nothing, `a`, `b`; then with
// `a.owner` set to `b` (a script variable; 1.7 has no `owner` field), then
// with `a` linked to `b`, then with `b.owner` set to `a`, passing `a` through
// `b`.
main()
{
	precacheModel( "com_bomb_objective" );
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::cb;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread run();
}

cb() {}

row( name, over, pass )
{
	r = bulletTrace( over.origin + ( 0, 0, 100 ), over.origin - ( 0, 0, 20 ), 0, pass );
	met = isDefined( r["entity"] ) && r["entity"] == over;
	logPrint( "PROBE pass " + name + " " + met + " " + r["fraction"] + "\n" );
}

run()
{
	wait 0.05;
	a = spawn( "script_model", ( 429, 126, 1500 ) );
	a setModel( "com_bomb_objective" );
	b = spawn( "script_model", ( 629, 126, 1500 ) );
	b setModel( "com_bomb_objective" );
	wait 0.05;
	row( "none", a, undefined );
	row( "self", a, a );
	row( "other", a, b );
	a.owner = b;
	row( "owner_var", a, b );
	a linkTo( b );
	wait 0.05;
	row( "linked_parent", a, b );
	row( "linked_self", a, a );
	b.owner = a;
	row( "owned_var", b, a );
	logPrint( "PROBE pass done\n" );
}
