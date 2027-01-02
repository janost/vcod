// vcod's bulletTrace pass probe for mp_countdown (docs/research/cod4-collision.md
// 3.4.1.2), run by tools/run_probe_cod4_gsc.sh: two bomb objective script
// models in the open air over the map's middle, `a` and `b`, 200 units
// apart. Each row traces straight down through `a` passing an entity and
// logs whether the trace met `a`: passing nothing, `a`, `b`; then with
// `a.owner` set to `b` (a script variable; 1.7 has no `owner` field), then
// with `a` linked to `b`, then with `b.owner` set to `a`, passing `a` through
// `b`. Where the map has the hollow brush model `missile06`, `brushes` writes
// its origin and its angles, at rest and during a move and a turn, and traces
// its side and its middle in the same frame (cod11-movers.md 9.1), then again
// at the map load (`load`) and after `notSolid`, `solid`, `hide` and `delete`.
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
	m = getEnt( "missile06", "targetname" );
	if( isDefined( m ) )
	{
		m.origin = ( 829, 126, 1500 );
		brush( "load", m, m.origin );
	}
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
	if( isDefined( m ) )
		brushes( m, ( 829, 126, 1500 ), ( 1029, 126, 1500 ) );
	logPrint( "PROBE pass done\n" );
}

brush( name, m, at )
{
	r = bulletTrace( at + ( 0, 0, 200 ), at - ( 0, 0, 200 ), 0, undefined );
	met = isDefined( r["entity"] ) && r["entity"] == m;
	logPrint( "PROBE pass " + name + " " + met + " " + r["fraction"] + "\n" );
}

other_thread( name, m, at )
{
	level waittill( "written" );
	brush( name, m, at );
}

brushes( m, a, b )
{
	side = ( 40, 0, 0 );
	m.origin = a;
	brush( "rest_origin", m, a + side );
	m.origin = b;
	brush( "rest_origin_old", m, a + side );
	brush( "rest_origin_new", m, b + side );
	brush( "rest_middle", m, b );
	level thread other_thread( "rest_angles_thread", m, b );
	m.angles = ( 90, 0, 0 );
	brush( "rest_angles", m, b );
	level notify( "written" );
	wait 0.05;
	m.angles = ( 0, 0, 0 );

	m moveTo( a, 2 );
	wait 0.5;
	level thread other_thread( "move_origin_thread", m, b + side );
	m.origin = b;
	brush( "move_origin", m, b + side );
	level notify( "written" );
	m rotatePitch( 90, 2 );
	wait 0.5;
	m.angles = ( 0, 0, 0 );
	brush( "turn_angles_0", m, b );
	brush( "turn_side_0", m, b + side );
	m.angles = ( 90, 0, 0 );
	brush( "turn_angles_90", m, b );

	m.angles = ( 0, 0, 0 );
	m notSolid();
	brush( "notsolid", m, b );
	wait 0.05;
	brush( "notsolid_later", m, b );
	m solid();
	brush( "solid", m, b );
	m hide();
	brush( "hide", m, b );
	m delete();
	brush( "delete", m, b );
}
